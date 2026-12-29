package com.kovelyx.tv.core.auth

import com.kovelyx.maintenance.ui.checkProfilePage
import com.kovelyx.maintenance.ui.checkDeltaPage
import com.kovelyx.maintenance.ui.SyncRows
import com.kovelyx.maintenance.ui.mergeSyncRows
import com.kovelyx.maintenance.ui.sendSyncBatches
import com.kovelyx.tv.BuildConfig
import com.kovelyx.tv.data.local.ServerConfigurationStore
import android.content.Context
import android.util.Log
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import android.os.SystemClock
import org.json.JSONArray
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONObject
import java.util.concurrent.TimeUnit

/**
 * Client indépendant Workers / Better Auth : PAS de jeton Legacy.
 * La session native est conservée chiffrée par Android Keystore, puis
 * vérifiée avec /v1/me après un redémarrage. Si le serveur ne répond pas, elle
 * reste utilisable hors ligne jusqu'à la prochaine vérification.
 */
internal object CloudflareTvAccountClient {
    data class Account(val id: String, val email: String, val bearerToken: String)
    /** Read once per process: choosing another server restarts the application. */
    @Volatile private var serverUrl: String = BuildConfig.KOVELYX_CLOUD_URL.trim().trimEnd('/')
    val enabled: Boolean get() = serverUrl.startsWith("https://")

    private val _sessionVerified = MutableStateFlow(false)
    /** False while the current session has not been confirmed by its server since launch. */
    val sessionVerified: StateFlow<Boolean> = _sessionVerified.asStateFlow()
    private val client = OkHttpClient.Builder()
        .addInterceptor { chain ->
            val request = chain.request()
            val builder = request.newBuilder()
                .header("Accept", "application/json")
                .header("User-Agent", "Kovelyx-Client")
            if (request.method != "GET" && request.method != "HEAD") {
                builder.header("Origin", serverUrl)
            }
            chain.proceed(builder.build())
        }
        .connectTimeout(20, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .followRedirects(false)
        .build()
    @Volatile
    var account: Account? = null
        private set
    private val sessionLock = Any()
    private var sessionRevision = 0L
    private var sessionStore: CloudflareTvSessionStore? = null

    /** Prepare private encrypted persistence synchronously before a fast user sign-in. */
    @Volatile var installation: String = ""
        private set

    fun initialize(context: Context) {
        synchronized(sessionLock) {
            if (account == null) serverUrl = ServerConfigurationStore(context.applicationContext).loadActive().backendUrl
            if (sessionStore == null) sessionStore = CloudflareTvSessionStore(context)
            if (installation.isEmpty()) {
                val prefs = context.getSharedPreferences("kovelyx_device", Context.MODE_PRIVATE)
                installation = prefs.getString("installation", null) ?: java.util.UUID.randomUUID().toString().also {
                    prefs.edit().putString("installation", it).apply()
                }
            }
        }
    }

    /**
     * Called from AuthManager at process startup. A refused session is discarded. When the
     * server cannot answer, the last session it verified is reopened with [sessionVerified]
     * left false until [recheckSession] succeeds.
     */
    suspend fun restoreSession(context: Context): Account? = withContext(Dispatchers.IO) {
        // Sign-out may happen while /v1/me is still in flight: a stale
        // verification must never resurrect a deleted local session.
        initialize(context)
        val startingRevision = synchronized(sessionLock) { sessionRevision }
        val saved = sessionStore?.load(serverUrl) ?: return@withContext null
        if (!enabled) return@withContext null
        val outcome = checkSession(saved)
        if (outcome == TvSessionCheck.REJECTED) {
            invalidateRestoredSessionIfCurrent(startingRevision)
            return@withContext null
        }
        synchronized(sessionLock) {
            if (sessionRevision != startingRevision) null
            else {
                if (account == null) {
                    account = saved
                    _sessionVerified.value = outcome == TvSessionCheck.VERIFIED
                }
                account
            }
        }
    }

    /** Verify a session that was reopened without its server. */
    suspend fun recheckSession(): TvSessionCheck = withContext(Dispatchers.IO) {
        val (active, startingRevision) = synchronized(sessionLock) { account to sessionRevision }
        if (active == null) return@withContext TvSessionCheck.REJECTED
        val outcome = checkSession(active)
        synchronized(sessionLock) {
            // A new sign-in made in the meantime is never affected by an older answer.
            if (sessionRevision != startingRevision) return@withContext TvSessionCheck.UNREACHABLE
            if (outcome == TvSessionCheck.VERIFIED) _sessionVerified.value = true
        }
        if (outcome == TvSessionCheck.REJECTED) invalidateRestoredSessionIfCurrent(startingRevision)
        outcome
    }

    private fun checkSession(saved: Account): TvSessionCheck = try {
        val request = Request.Builder()
            .url("$serverUrl/v1/me")
            .header("Authorization", "Bearer ${saved.bearerToken}")
            .get()
            .build()
        // Opening the application must not wait for the usual 20 to 30 second limits.
        client.newBuilder().callTimeout(8, TimeUnit.SECONDS).build().newCall(request).execute().use { response ->
            val id = if (response.code != 200) null else
                runCatching { JSONObject(response.body?.string().orEmpty()).optString("id") }.getOrNull()
            classifyTvSessionCheck(response.code, saved.id, id)
        }
    } catch (error: Exception) {
        // Network failure: keep the encrypted credentials.
        Log.w("KovelyxTvAuth", "Impossible de vérifier la session sauvegardée", error)
        TvSessionCheck.UNREACHABLE
    }

    private fun invalidateRestoredSessionIfCurrent(expectedRevision: Long) {
        synchronized(sessionLock) {
            // A stale /v1/me 401 from the previous account must never erase
            // the encrypted token saved by a newer successful sign-in.
            if (sessionRevision == expectedRevision) {
                sessionRevision += 1L
                account = null
                _sessionVerified.value = false
                deltaSnapshot = null
                batchAccount = null
                sessionStore?.clear()
            }
        }
    }

    private suspend fun post(endpoint: String, email: String, password: String): Pair<JSONObject,String> =
        withContext(Dispatchers.IO) {
            check(enabled) { "Kovelyx Cloudflare non configuré" }
            val json = JSONObject().put("email", email.trim()).put("password", password)
            if (endpoint == "sign-up") json.put("name", email.substringBefore('@').take(48).ifBlank { "Kovelyx" })
            val route = if (endpoint == "sign-up") "sign-up/email" else "sign-in/email"
            val request = Request.Builder()
                .url(serverUrl + "/api/auth/" + route)
                .header("Accept", "application/json")
                // Better Auth requires a trusted Origin for mutations. The native
                // app uses the same HTTPS Worker host rather than a browser origin.
                .header("Origin", serverUrl)
                .post(json.toString().toRequestBody("application/json".toMediaType()))
                .build()
            client.newCall(request).execute().use { response ->
                val body = response.body?.string().orEmpty()
                check(response.isSuccessful) { "Kovelyx Cloud : HTTP ${response.code}" }
                JSONObject(body) to response.header("set-auth-token").orEmpty()
            }
        }

    suspend fun signUp(email: String, password: String) {
        throw UnsupportedOperationException("Les inscriptions Kovelyx sont fermées.")
    }

    suspend fun signIn(email: String, password: String): Account {
        val (body, headerToken) = post("sign-in", email, password)
        val user = body.optJSONObject("user") ?: error("Kovelyx Cloud : utilisateur absent")
        val id = user.optString("id")
        val address = user.optString("email")
        val token = headerToken.ifBlank { body.optString("token") }
        check(id.isNotBlank() && address.isNotBlank() && token.length >= 16) {
            "Kovelyx Cloud : jeton invalide"
        }
        return Account(id, address, token).also { signedIn ->
            synchronized(sessionLock) {
                sessionRevision += 1L
                account = signedIn
                _sessionVerified.value = true
                runCatching {
                    sessionStore?.save(signedIn, serverUrl)
                }.onFailure { error ->
                    Log.w("KovelyxTvAuth", "Session connectée mais stockage chiffré indisponible", error)
                }
            }
        }
    }

    /** Always clear the device first; network revocation must never block local logout. */
    suspend fun signOut() {
        val token = account?.bearerToken
        clearLocalSession()
        if (!token.isNullOrBlank()) revokePreviousSession(token)
    }

    /** Revokes only the captured old token, never a later account's new session. */
    suspend fun revokePreviousSession(previousBearerToken: String) {
        if (!enabled || previousBearerToken.isBlank()) return
        withContext(Dispatchers.IO) {
            val request = Request.Builder()
                .url(serverUrl + "/api/auth/sign-out")
                .header("Authorization", "Bearer $previousBearerToken")
                .header("Origin", serverUrl)
                .post("{}".toRequestBody("application/json".toMediaType()))
                .build()
            client.newCall(request).execute().use { response ->
                if (!response.isSuccessful) {
                    Log.w("KovelyxTvAuth", "Ancienne session non révoquée HTTP ${response.code}; déconnexion locale déjà effective")
                }
            }
        }
    }

    suspend fun getCloudProfileNames(): List<String> = withContext(Dispatchers.IO) {
        val loggedIn = checkNotNull(account) { "Compte Kovelyx Cloud non connecté" }
        check(enabled) { "Kovelyx Cloudflare non configuré" }
        val request = Request.Builder()
            .url(serverUrl + "/v1/profiles")
            .header("Authorization", "Bearer ${loggedIn.bearerToken}")
            .header("Accept", "application/json")
            .get()
            .build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful) { "Kovelyx Cloud : profils HTTP ${response.code}" }
            val json = JSONObject(response.body?.string().orEmpty())
            val profiles = json.optJSONArray("profiles") ?: return@use emptyList()
            (0 until profiles.length()).mapNotNull { index ->
                profiles.optJSONObject(index)?.optString("displayName")?.takeIf { it.isNotBlank() }
            }
        }
    }

    /**
     * Creates the first cloud profile only for a genuinely empty account.
     * TV keeps the returned D1 UUID; numeric local profile IDs are not cloud IDs.
     */
    suspend fun createCloudProfile(displayName: String): String = withContext(Dispatchers.IO) {
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        check(enabled) { "Kovelyx Cloudflare non configuré" }
        require(displayName.isNotBlank() && displayName.length <= 64)
        val root = serverUrl
        val data = JSONObject().put("displayName", displayName.trim())
        val request = Request.Builder()
            .url("$root/v1/profiles")
            .header("Authorization", "Bearer ${active.bearerToken}")
            .header("Origin", root)
            .post(data.toString().toRequestBody("application/json".toMediaType()))
            .build()
        client.newCall(request).execute().use { response ->
            check(response.code == 201) { "Création du profil Cloudflare HTTP ${response.code}" }
            val id = JSONObject(response.body?.string().orEmpty())
                .optJSONObject("profile")?.optString("id").orEmpty()
            check(id.matches(Regex("[a-fA-F0-9-]{36}"))) {
                "Le serveur a renvoyé un profil Cloudflare invalide."
            }
            id
        }
    }

    /** Stable D1 profile IDs must be used instead of the TV's local numeric index. */
    suspend fun cloudProfiles(): List<Pair<String, String>> = withContext(Dispatchers.IO) {
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        val request = Request.Builder()
            .url(serverUrl + "/v1/profiles")
            .header("Authorization", "Bearer ${active.bearerToken}")
            .get().build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful) { "Cloudflare profils HTTP ${response.code}" }
            val entries = JSONObject(response.body?.string().orEmpty())
                .optJSONArray("profiles") ?: return@use emptyList()
            (0 until entries.length()).mapNotNull { i ->
                entries.optJSONObject(i)?.let { data ->
                    val id = data.optString("id")
                    if (id.length == 36) id to data.optString("displayName") else null
                }
            }
        }
    }

    private data class DeltaSnapshot(
        val account: Account, val profileId: String, val cursor: Long,
        val snapshot: SyncRows<JSONObject>, val startedAt: Long
    )
    private val syncReadMutex = Mutex()
    @Volatile private var deltaSnapshot: DeltaSnapshot? = null
    @Volatile private var batchAccount: Account? = null

    internal suspend fun readCatalogueAccess(profileId: String): JSONObject = withContext(Dispatchers.IO) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(account)
        val request = Request.Builder()
            .url(serverUrl + "/v1/catalogue-access?profileId=$profileId")
            .header("Authorization", "Bearer ${active.bearerToken}").get().build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful && account == active) { "Accès catalogue indisponible" }
            JSONObject(response.body?.string().orEmpty())
        }
    }

    suspend fun syncRows(profileId: String, snapshotKind: String? = null, snapshotHash: String? = null, guard: () -> Unit = {}): List<JSONObject> = withContext(Dispatchers.IO) {
        syncReadMutex.withLock {
            val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
            require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
            require((snapshotKind == null && snapshotHash == null) ||
                (snapshotKind in setOf("collections", "layout") && snapshotHash?.matches(Regex("[a-f0-9]{64}")) == true))
            val catalogueQuery = if (snapshotKind == null) "" else "&snapshotKind=$snapshotKind&snapshotHash=$snapshotHash"
            var delta = snapshotKind == null
            val cached = deltaSnapshot?.takeIf {
                delta && it.account == active && it.profileId == profileId &&
                    SystemClock.elapsedRealtime() - it.startedAt < 6L * 60 * 60 * 1000
            }
            if (delta && cached == null) deltaSnapshot = null
            var cursor = cached?.cursor ?: 0L
            val changed = mutableListOf<JSONObject>()
            val all = mutableListOf<JSONObject>()
            var offset = 0
            var profileCursor = if (snapshotKind == null) "start" else ""
            var resetOnce = false
            while (true) {
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                guard()
                check(account == active) { "Compte modifié" }
                val query = if (delta) "&mode=delta&since=$cursor" else ""
                val cursorQuery = if (profileCursor.isEmpty()) "" else "&profileCursor=$profileCursor"
                val request = Request.Builder()
                    .url(serverUrl +
                        "/v1/sync?profileId=$profileId&offset=$offset&limit=25$catalogueQuery$query$cursorQuery")
                    .header("Authorization", "Bearer ${active.bearerToken}").get().build()
                val page = client.newCall(request).execute().use { response ->
                    check(response.isSuccessful && account == active) {
                        "Cloudflare sync HTTP ${response.code} ou compte modifié"
                    }
                    JSONObject(response.body?.string().orEmpty())
                }
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                guard()
                val values = page.getJSONArray("items")
                check(values.length() <= 25) { "Page Cloudflare trop grande" }
                val rows = List(values.length()) { values.getJSONObject(it) }
                val partial = if (page.has("partial")) {
                    checkNotNull(page.opt("partial") as? Boolean) { "Fin de page Cloudflare invalide" }
                } else null
                if (delta && page.optInt("syncVersion") == 1) {
                    if (page.optBoolean("reset")) {
                        check(!resetOnce) { "Curseur Cloudflare invalide" }
                        resetOnce = true
                        cursor = 0L
                        changed.clear()
                        deltaSnapshot = null
                        continue
                    }
                    val next = page.getLong("nextSince")
                    var previous = cursor
                    for (row in rows) {
                        val seq = row.getLong("syncSeq")
                        check(seq > previous) { "Delta Cloudflare désordonné" }
                        previous = seq
                    }
                    check(next == previous && rows.size <= 25 && changed.size + rows.size <= 100000) { "Pagination delta invalide" }
                    changed.addAll(rows)
                    cursor = next
                    if (checkDeltaPage(rows.size, partial)) {
                        continue
                    }
                    kotlinx.coroutines.currentCoroutineContext().ensureActive()
                    guard()
                    check(account == active) { "Compte modifié" }
                    val prior = if (resetOnce) null else cached
                    if (changed.isEmpty() && prior != null) {
                        batchAccount = active
                        return@withLock prior.snapshot.rows
                    }
                    fun key(row: JSONObject) = row.getString("category") to row.getString("itemKey")
                    val merged = mergeSyncRows(prior?.snapshot, changed, ::key)
                    kotlinx.coroutines.currentCoroutineContext().ensureActive()
                    guard()
                    check(account == active) { "Compte modifié" }
                    deltaSnapshot = if (merged.lengths != null)
                        DeltaSnapshot(active, profileId, cursor, merged, prior?.startedAt ?: SystemClock.elapsedRealtime()) else null
                    batchAccount = active
                    return@withLock merged.rows
                }
                if (delta) {
                    check(page.has("nextOffset")) { "Protocole Cloudflare inattendu" }
                    delta = false
                    deltaSnapshot = null
                    batchAccount = null
                    changed.clear()
                }
                check(page.has("nextOffset")) { "Fin de page Cloudflare indéterminée" }
                val next = if (page.isNull("nextOffset")) null else page.getInt("nextOffset")
                val cursorValue = if (page.isNull("nextCursor")) null else page.getString("nextCursor")
                profileCursor = checkProfilePage(offset, rows.size, next, profileCursor, cursorValue, partial)
                if (snapshotKind != null) {
                    val limit = com.kovelyx.cloud.catalogues.CATALOGUE_MAX_PARTS
                    check(offset + rows.size <= limit && (next == null || next < limit)) {
                        "Trop de blocs pour le catalogue distant"
                    }
                }
                all.addAll(rows)
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                guard()
                check(account == active) { "Compte modifié" }
                if (next == null) return@withLock all
                offset = next
            }
            @Suppress("UNREACHABLE_CODE")
            error("Pagination interrompue")
        }
    }

    data class SyncWrite(val category: String, val key: String, val payload: JSONObject, val revision: Int)

    suspend fun writeSyncBatch(profileId: String, items: List<SyncWrite>, guard: () -> Unit) = withContext(Dispatchers.IO) {
        if (items.isEmpty()) return@withContext
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        sendSyncBatches(items, guard) { chunk ->
            check(account == active) { "Compte modifié" }
            if (batchAccount != active) {
                for (item in chunk) {
                    kotlinx.coroutines.currentCoroutineContext().ensureActive()
                    guard()
                    check(account == active) { "Compte modifié" }
                    writeSync(profileId, item.category, item.key, item.payload, item.revision)
                }
            } else {
                val entries = JSONArray()
                for (item in chunk) entries.put(JSONObject()
                    .put("category", item.category).put("itemKey", item.key)
                    .put("revision", item.revision).put("deleted", false).put("payload", item.payload))
                val body = JSONObject().put("profileId", profileId).put("items", entries)
                val request = Request.Builder().url(serverUrl + "/v1/sync-batch")
                    .header("Authorization", "Bearer ${active.bearerToken}")
                    .post(body.toString().toRequestBody("application/json".toMediaType())).build()
                client.newCall(request).execute().use { response ->
                    check(response.isSuccessful && account == active) { "Cloudflare sync HTTP ${response.code} ou compte modifié" }
                    check(JSONObject(response.body?.string().orEmpty()).optInt("written") == chunk.size) { "Lot Cloudflare non confirmé" }
                }
            }
        }
    }

    private suspend fun postCatalogue(path: String, body: JSONObject) = withContext(Dispatchers.IO) {
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        val request = Request.Builder().url(serverUrl + path)
            .header("Authorization", "Bearer ${active.bearerToken}")
            .post(body.toString().toRequestBody("application/json".toMediaType())).build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful && account?.id == active.id) { "Catalogue Cloudflare HTTP ${response.code}" }
        }
    }
    suspend fun putCatalogueChunk(profile: String, kind: String, hash: String, index: Int, text: String) {
        postCatalogue("/v1/catalogue-chunk", JSONObject().put("profileId", profile).put("category", "catalogues")
            .put("itemKey", "snapshot:$kind:$hash:${index.toString().padStart(6, '0')}")
            .put("revision", 0).put("deleted", false).put("payload", JSONObject().put("index", index).put("text", text)))
    }
    suspend fun publishCatalogueHead(profile: String, kind: String, head: com.kovelyx.cloud.catalogues.CatalogueHead) {
        postCatalogue("/v1/catalogue-manifest", JSONObject().put("profileId", profile).put("kind", kind)
            .put("sha256", head.sha256).put("parts", head.parts).put("utf8Bytes", head.utf8Bytes).put("revision", head.revision))
    }

    suspend fun writeSync(
        profileId: String,
        category: String,
        itemKey: String,
        payload: JSONObject,
        revision: Int = 0,
        deleted: Boolean = false
    ) = withContext(Dispatchers.IO) {
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val body = JSONObject()
            .put("profileId", profileId).put("category", category)
            .put("itemKey", itemKey).put("payload", payload)
            .put("revision", revision).put("deleted", deleted)
        val request = Request.Builder()
            .url(serverUrl + "/v1/sync")
            .header("Authorization", "Bearer ${active.bearerToken}")
            .post(body.toString().toRequestBody("application/json".toMediaType()))
            .build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful && account?.bearerToken == active.bearerToken) {
                "Cloudflare sync HTTP ${response.code} ou compte modifié"
            }
        }
    }

    fun clearLocalSession() {
        synchronized(sessionLock) {
            sessionRevision += 1L
            account = null
            _sessionVerified.value = false
            deltaSnapshot = null
            batchAccount = null
            sessionStore?.clear()
        }
    }
    suspend fun cloudProfileDetails(): List<JSONObject> = withContext(Dispatchers.IO) {
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        val request = Request.Builder().url(serverUrl + "/v1/profiles")
            .header("Authorization", "Bearer ${active.bearerToken}").get().build()
        client.newCall(request).execute().use { response ->
            if (isTransientCloudStatus(response.code)) throw CloudUnavailableException("Profils HTTP ${response.code}")
            check(response.isSuccessful && account?.id == active.id) { "Profils Cloudflare indisponibles" }
            val rows = JSONObject(response.body?.string().orEmpty()).optJSONArray("profiles") ?: return@use emptyList()
            (0 until rows.length()).mapNotNull { rows.optJSONObject(it) }
        }
    }
    /** Delete the owned remote profile before removing the local TV copy. */
    suspend fun deleteCloudProfile(profileId: String) = withContext(Dispatchers.IO) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        val request = Request.Builder()
            .url(serverUrl + "/v1/profiles?profileId=$profileId")
            .header("Authorization", "Bearer ${active.bearerToken}")
            .delete().build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful && account?.bearerToken == active.bearerToken) {
                "Suppression du profil Cloudflare non confirmée (HTTP ${response.code})"
            }
        }
    }

    private suspend fun profilePinRequest(
        path: String, method: String, payload: JSONObject? = null
    ): Pair<Int, JSONObject> = withContext(Dispatchers.IO) {
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        val root = serverUrl
        val builder = Request.Builder().url(root + path)
            .header("Authorization", "Bearer ${active.bearerToken}")
            .header("Origin", root)
        val body = (payload ?: JSONObject()).toString().toRequestBody("application/json".toMediaType())
        when (method) {
            "GET" -> builder.get()
            "POST" -> builder.post(body)
            "DELETE" -> builder.delete(body)
            else -> error("Méthode PIN non valide")
        }
        client.newCall(builder.build()).execute().use { response ->
            check(account?.bearerToken == active.bearerToken) { "Compte changé pendant la validation du PIN" }
            if (isTransientCloudStatus(response.code)) throw CloudUnavailableException("PIN HTTP ${response.code}")
            response.code to JSONObject(response.body?.string().orEmpty())
        }
    }

    /** These PIN endpoints are owned by Better Auth and isolated from kv_sync. */
    suspend fun cloudProfilePinStates(): Map<String, Boolean> {
        // /v1/profile-pins lists only locked rows; /v1/profiles supplies
        // explicit true/false flags for every profile belonging to the account.
        val active = checkNotNull(account) { "Compte Kovelyx non connecté" }
        val rows = cloudProfileDetails()
        check(account?.bearerToken == active.bearerToken) { "Compte modifié" }
        return rows.mapNotNull { row ->
            val id = row.optString("id")
            val enabled = row.opt("pinEnabled") as? Boolean ?: return@mapNotNull null
            id.takeIf { it.matches(Regex("[a-fA-F0-9-]{36}")) }?.let { it to enabled }
        }.groupBy { it.first }.mapNotNull { (id, entries) ->
            entries.singleOrNull()?.let { id to it.second }
        }.toMap()
    }

    /** Returns false only when the old PIN is required by the server. */
    suspend fun setCloudProfilePin(profileId: String, pin: String, currentPin: String?): Boolean {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val payload = JSONObject().put("profileId", profileId).put("pin", pin)
        currentPin?.let { payload.put("currentPin", it) }
        val (status, data) = profilePinRequest("/v1/profile-pin", "POST", payload)
        if (status == 409 && data.optString("code") == "PIN_REQUIRED") return false
        check(status in 200..299) { "Code PIN Cloudflare refusé (HTTP $status)" }
        return true
    }

    suspend fun clearCloudProfilePin(profileId: String, currentPin: String?) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val payload = JSONObject().put("profileId", profileId)
        currentPin?.let { payload.put("currentPin", it) }
        val (status, _) = profilePinRequest("/v1/profile-pin", "DELETE", payload)
        check(status == 200) { "Suppression PIN Cloudflare refusée (HTTP $status)" }
    }

    suspend fun verifyCloudProfilePin(profileId: String, pin: String): Pair<Boolean, Int> {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val (status, data) = profilePinRequest("/v1/profile-pin/verify", "POST",
            JSONObject().put("profileId", profileId).put("pin", pin))
        check(status == 200) { "Vérification PIN Cloudflare indisponible (HTTP $status)" }
        return data.optBoolean("unlocked", false) to data.optInt("retryAfterSeconds", 0)
    }

    suspend fun renameCloudProfile(profileId: String, name: String) = withContext(Dispatchers.IO) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(account)
        val body = JSONObject().put("displayName", name).toString().toRequestBody("application/json".toMediaType())
        val request = Request.Builder().url(serverUrl + "/v1/profiles?profileId=$profileId")
            .header("Authorization", "Bearer ${active.bearerToken}").patch(body).build()
        client.newCall(request).execute().use { check(it.isSuccessful && account?.id == active.id) { "Nom de profil non synchronisé" } }
    }
    private fun mediaUrl(profileId: String, kind: String): String {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")) && kind in setOf("avatar", "background"))
        return serverUrl + "/v1/profile-media?profileId=$profileId&kind=$kind"
    }
    suspend fun uploadProfileMedia(profileId: String, kind: String, expected: String?, image: com.kovelyx.cloud.media.ProfileImageBytes): String = withContext(Dispatchers.IO) {
        val active = checkNotNull(account)
        val request = Request.Builder().url(mediaUrl(profileId, kind))
            .header("Authorization", "Bearer ${active.bearerToken}").header("If-Match", expected ?: "none")
            .put(image.bytes.toRequestBody(image.mime.toMediaType())).build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful && account?.id == active.id) { "Le service d’images est indisponible ou doit être mis à jour (HTTP ${response.code})." }
            JSONObject(response.body?.string().orEmpty()).getString("version")
        }
    }
    suspend fun downloadProfileMedia(profileId: String, kind: String, version: String): com.kovelyx.cloud.media.ProfileImageBytes = withContext(Dispatchers.IO) {
        require(version.matches(Regex("[a-f0-9]{64}")))
        val active = checkNotNull(account)
        val request = Request.Builder().url(mediaUrl(profileId, kind) + "&version=$version")
            .header("Authorization", "Bearer ${active.bearerToken}").get().build()
        client.newCall(request).execute().use { response ->
            check(response.isSuccessful && account?.id == active.id) { "Image privée inaccessible" }
            val body = checkNotNull(response.body)
            val output = java.io.ByteArrayOutputStream()
            body.byteStream().use { input ->
                val buffer = ByteArray(8192)
                while (true) {
                    val n = input.read(buffer); if (n < 0) break
                    check(output.size() + n <= com.kovelyx.cloud.media.MAX_PROFILE_MEDIA_BYTES) { "Image distante trop volumineuse" }
                    output.write(buffer, 0, n)
                }
            }
            com.kovelyx.cloud.media.ProfileImageBytes(response.header("Content-Type").orEmpty().substringBefore(';'), output.toByteArray())
        }
    }
    suspend fun removeProfileMedia(profileId: String, kind: String, expected: String?) = withContext(Dispatchers.IO) {
        val active = checkNotNull(account)
        val request = Request.Builder().url(mediaUrl(profileId, kind))
            .header("Authorization", "Bearer ${active.bearerToken}").header("If-Match", expected ?: "none").delete().build()
        client.newCall(request).execute().use { check(it.isSuccessful && account?.id == active.id) { "Suppression d’image non confirmée" } }
    }
}
