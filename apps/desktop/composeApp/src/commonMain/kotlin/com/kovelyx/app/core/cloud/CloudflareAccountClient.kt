package com.kovelyx.app.core.cloud

import com.kovelyx.maintenance.ui.checkProfilePage
import com.kovelyx.maintenance.ui.checkDeltaPage
import com.kovelyx.maintenance.ui.SyncRows
import com.kovelyx.maintenance.ui.mergeSyncRows
import com.kovelyx.maintenance.ui.sendSyncBatches
import com.kovelyx.app.core.network.ServerConfigurationRepository
import com.kovelyx.app.core.network.officialConfiguration
import com.kovelyx.app.features.addons.RawHttpResponse
import com.kovelyx.app.features.addons.httpRequestRaw
import com.kovelyx.app.core.auth.CloudflareCredentialStore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.time.TimeSource
import kotlin.time.TimeMark
import kotlin.time.Duration.Companion.hours
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/**
 * API Cloudflare D1 / Better Auth Kovelyx. Ne pas injecter une URL workers.dev
 * dans le client fournisseur historique : les protocoles sont incompatibles.
 *
 * Sessions sauvegardées uniquement avec les mécanismes sécurisés de l'OS
 * (Android Keystore / Windows DPAPI), vérifiées auprès du serveur à chaque lancement.
 * Si le serveur ne répond pas, la dernière session vérifiée reste utilisable hors ligne
 * jusqu'à la prochaine vérification. Elle n'est envoyée qu'au serveur qui l'a ouverte.
 */
object CloudflareAccountClient {
    data class Session(val userId: String, val email: String, val bearerToken: String, val serverUrl: String)
    private val json = Json { ignoreUnknownKeys = true }
    private var session: Session? = null

    private val checkScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private const val RESTORE_TIMEOUT_MS = 8_000L

    private val _sessionVerified = MutableStateFlow(false)
    /** False while the current session has not been confirmed by its server since launch. */
    val sessionVerified: StateFlow<Boolean> = _sessionVerified.asStateFlow()

    private val serverUrl: String get() = ServerConfigurationRepository.active.value.backendUrl.trimEnd('/')
    val enabled: Boolean get() = serverUrl.startsWith("https://")
    val currentSession: Session? get() = session

    private fun base(): String {
        check(enabled) { "Kovelyx Cloudflare non configuré" }
        return serverUrl
    }

    private suspend fun send(method: String, url: String, headers: Map<String, String>, body: String): RawHttpResponse = try {
        httpRequestRaw(
            method = method, url = url, headers = headers, body = body,
            followRedirects = false, maxResponseBodyBytes = 131072
        )
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        throw CloudUnavailableException(error.message, error)
    }

    private suspend fun request(path: String, body: String, account: Session? = null, method: String = "POST"): Pair<String, Map<String,String>> {
        // An authenticated request always targets the server that opened the session,
        // even when another server is selected while it is in flight.
        val server = account?.serverUrl ?: base()
        val headers = mutableMapOf(
            "Accept" to "application/json",
            "Content-Type" to "application/json",
            // Better Auth rejects native sign-in/sign-out without a trusted Origin.
            // Use only the selected HTTPS account server, never a Nuvio domain.
            "Origin" to server,
            "User-Agent" to "Kovelyx-Client"
        )
        if (account != null) headers["Authorization"] = "Bearer ${account.bearerToken}"
        val response = send(method, server + path, headers, body)
        if (response.status !in 200..299) {
            val description = runCatching {
                json.parseToJsonElement(response.body).jsonObject["message"]?.jsonPrimitive?.content
            }.getOrNull().orEmpty()
            val message = "Kovelyx Cloud : HTTP ${response.status}" + if (description.isNotBlank()) " — $description" else ""
            if (isTransientCloudStatus(response.status)) throw CloudUnavailableException(message)
            error(message)
        }
        return response.body to response.headers
    }

    private fun loadSavedSession(): Session? {
        if (!enabled) return null
        val raw = runCatching { CloudflareCredentialStore.load() }.getOrNull() ?: return null
        val saved = runCatching {
            val data = json.parseToJsonElement(raw).jsonObject
            Session(
                userId = data["id"]?.jsonPrimitive?.content.orEmpty(),
                email = data["email"]?.jsonPrimitive?.content.orEmpty(),
                bearerToken = data["bearer"]?.jsonPrimitive?.content.orEmpty(),
                // Sessions saved before custom servers existed belong to the built-in one.
                serverUrl = data["server"]?.jsonPrimitive?.content ?: officialConfiguration().backendUrl
            )
        }.getOrNull()
        if (saved == null || saved.userId.isBlank() || saved.email.isBlank() ||
            saved.bearerToken.length < 16) {
            CloudflareCredentialStore.clear()
            return null
        }
        return saved.takeIf { it.serverUrl == base() }
    }

    private suspend fun checkSession(account: Session): SessionCheck = try {
        val response = send(
            "GET", account.serverUrl + "/v1/me",
            mapOf("Authorization" to "Bearer ${account.bearerToken}"), ""
        )
        val me = runCatching { json.parseToJsonElement(response.body).jsonObject }.getOrNull()
        classifySessionCheck(
            status = response.status,
            expectedId = account.userId, expectedEmail = account.email,
            actualId = runCatching { me?.get("id")?.jsonPrimitive?.content }.getOrNull(),
            actualEmail = runCatching { me?.get("email")?.jsonPrimitive?.content }.getOrNull(),
        )
    } catch (_: CloudUnavailableException) {
        SessionCheck.Unreachable
    }

    /**
     * Restore encrypted credentials. A refused session is discarded. When the server cannot
     * answer, the last session it verified is reopened with [sessionVerified] left false.
     */
    suspend fun restoreSession(): Session? {
        val saved = loadSavedSession() ?: return null
        // The platform HTTP call blocks, so the time limit must not wait for its completion.
        val pending = checkScope.async { checkSession(saved) }
        val outcome = withTimeoutOrNull(RESTORE_TIMEOUT_MS) { pending.await() } ?: SessionCheck.Unreachable
        session?.let { return it }
        if (outcome == SessionCheck.Rejected) {
            CloudflareCredentialStore.clear()
            return null
        }
        session = saved
        _sessionVerified.value = outcome == SessionCheck.Verified
        return saved
    }

    /** Verify a session that was reopened without its server. */
    internal suspend fun recheckSession(): SessionCheck {
        val active = session ?: return SessionCheck.Rejected
        val outcome = checkSession(active)
        // A new sign-in made in the meantime is never affected by an older answer.
        if (session != active) return SessionCheck.Unreachable
        when (outcome) {
            SessionCheck.Verified -> _sessionVerified.value = true
            SessionCheck.Rejected -> clearLocalSession()
            SessionCheck.Unreachable -> Unit
        }
        return outcome
    }

    private fun persistSession(account: Session) {
        val serialized = buildJsonObject {
            put("id", account.userId)
            put("email", account.email)
            put("bearer", account.bearerToken)
            put("server", account.serverUrl)
        }.toString()
        runCatching { CloudflareCredentialStore.save(serialized) }
    }

    suspend fun signUp(email: String, password: String) {
        throw UnsupportedOperationException("Les inscriptions Kovelyx sont fermées.")
    }

    suspend fun signIn(email: String, password: String): Session {
        val server = base()
        val body = buildJsonObject {
            put("email", email.trim())
            put("password", password)
        }.toString()
        val (responseBody, responseHeaders) = request("/api/auth/sign-in/email", body)
        val result = json.parseToJsonElement(responseBody).jsonObject
        val user = result["user"]?.jsonObject ?: error("Kovelyx Cloud : utilisateur absent")
        val id = user["id"]?.jsonPrimitive?.content.orEmpty()
        val realEmail = user["email"]?.jsonPrimitive?.content.orEmpty()
        val headerToken = responseHeaders.entries.firstOrNull {
            it.key.equals("set-auth-token", ignoreCase = true)
        }?.value.orEmpty()
        val token = headerToken.ifBlank { result["token"]?.jsonPrimitive?.content.orEmpty() }
        check(id.isNotBlank() && realEmail.isNotBlank() && token.length >= 16) {
            "Kovelyx Cloud : session de connexion invalide"
        }
        check(server == base()) { "Serveur de comptes modifié" }
        return Session(id, realEmail, token, server).also {
            session = it
            _sessionVerified.value = true
            persistSession(it)
        }
    }

    suspend fun signOut() {
        val old = session
        session = null
        _sessionVerified.value = false
        deltaSnapshot = null
        batchSession = null
        CloudflareCredentialStore.clear()
        if (old != null) request("/api/auth/sign-out", "{}", old)
    }

    fun clearLocalSession() {
        session = null
        _sessionVerified.value = false
        deltaSnapshot = null
        batchSession = null
        CloudflareCredentialStore.clear()
    }

    /** Révoquer uniquement l'ancienne session sans toucher à une nouvelle connexion. */
    suspend fun revokePreviousSession(previous: Session) {
        request("/api/auth/sign-out", "{}", previous)
    }

    suspend fun accountProfiles(): JsonObject {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val response = send(
            "GET", active.serverUrl + "/v1/profiles",
            mapOf("Authorization" to "Bearer ${active.bearerToken}"), ""
        )
        val failure = "Kovelyx Cloud : profils indisponibles (HTTP ${response.status})"
        if (isTransientCloudStatus(response.status)) throw CloudUnavailableException(failure)
        check(response.status == 200) { failure }
        return json.parseToJsonElement(response.body).jsonObject
    }

    /** Retrieve the stable, server-owned UUID for each D1 profile. */
    suspend fun createProfile(displayName: String): String {
        require(displayName.isNotBlank() && displayName.length <= 64)
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject { put("displayName", displayName.trim()) }.toString()
        val (response, _) = request("/v1/profiles", body, active)
        return json.parseToJsonElement(response).jsonObject["profile"]
            ?.jsonObject?.get("id")?.jsonPrimitive?.content
            ?: error("Kovelyx Cloud : identifiant de profil absent")
    }

    suspend fun renameProfile(profileId: String, displayName: String) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        require(displayName.isNotBlank() && displayName.length <= 64)
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject { put("displayName", displayName.trim()) }.toString()
        request("/v1/profiles?profileId=$profileId", body, active, "PATCH")
    }

    suspend fun deleteProfile(profileId: String) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        request("/v1/profiles?profileId=$profileId", "{}", active, "DELETE")
    }

    /** PINs are private D1 rows, never part of the downloadable kv_sync payload. */
    suspend fun cloudProfilePins(): JsonObject {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val (body, _) = request("/v1/profile-pins", "", active, "GET")
        check(session?.bearerToken == active.bearerToken) { "Compte modifié" }
        return json.parseToJsonElement(body).jsonObject
    }

    suspend fun verifyCloudProfilePin(profileId: String, pin: String): JsonObject {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject { put("profileId", profileId); put("pin", pin) }.toString()
        val (response, _) = request("/v1/profile-pin/verify", body, active)
        check(session?.bearerToken == active.bearerToken) { "Compte modifié" }
        return json.parseToJsonElement(response).jsonObject
    }

    suspend fun setCloudProfilePin(profileId: String, pin: String, currentPin: String? = null) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject {
            put("profileId", profileId)
            put("pin", pin)
            currentPin?.let { put("currentPin", it) }
        }.toString()
        request("/v1/profile-pin", body, active)
        check(session?.bearerToken == active.bearerToken) { "Compte modifié" }
    }

    suspend fun clearCloudProfilePin(profileId: String, currentPin: String?) {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject {
            put("profileId", profileId)
            currentPin?.let { put("currentPin", it) }
        }.toString()
        request("/v1/profile-pin", body, active, "DELETE")
        check(session?.bearerToken == active.bearerToken) { "Compte modifié" }
    }

    internal suspend fun readCatalogueAccess(profileId: String, statusOnly: Boolean = false): JsonObject {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(session)
        val suffix = if (statusOnly) "&status=1" else ""
        val (body, _) = request("/v1/catalogue-access?profileId=$profileId$suffix", "", active, "GET")
        check(session == active) { "Session modifiée" }
        return json.parseToJsonElement(body).jsonObject
    }

    internal suspend fun writeCatalogueAccess(profileId: String, revision: Int, tmdb: String, trakt: String): JsonObject {
        val active = checkNotNull(session)
        val payload = buildJsonObject {
            put("profileId", profileId)
            put("revision", revision)
            put("consent", true)
            put("tmdbKey", tmdb)
            put("traktClientId", trakt)
        }.toString()
        val (body, _) = request("/v1/catalogue-access", payload, active)
        check(session == active) { "Session modifiée" }
        return json.parseToJsonElement(body).jsonObject
    }

    internal suspend fun removeCatalogueAccess(profileId: String, revision: Int): JsonObject {
        val active = checkNotNull(session)
        val payload = buildJsonObject {
            put("profileId", profileId)
            put("revision", revision)
        }.toString()
        val (body, _) = request("/v1/catalogue-access", payload, active, "DELETE")
        check(session == active) { "Session modifiée" }
        return json.parseToJsonElement(body).jsonObject
    }

    /** Optimistic, revision-aware write; HTTP 409 is intentionally returned as an error. */
    suspend fun writeSync(
        profileId: String, category: String, itemKey: String,
        payload: JsonObject, revision: Int = 0, deleted: Boolean = false
    ): JsonObject {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val data = buildJsonObject {
            put("profileId", profileId)
            put("category", category)
            put("itemKey", itemKey)
            put("revision", revision)
            put("deleted", deleted)
            put("payload", payload)
        }
        val (response, _) = request("/v1/sync", data.toString(), active)
        check(session == active) { "Compte modifié" }
        return json.parseToJsonElement(response).jsonObject
    }

    suspend fun putCatalogueChunk(profileId: String, kind: String, hash: String, index: Int, text: String) {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject {
            put("profileId", profileId); put("category", "catalogues")
            put("itemKey", "snapshot:$kind:$hash:${index.toString().padStart(6, '0')}")
            put("revision", 0); put("deleted", false)
            put("payload", buildJsonObject { put("index", index); put("text", text) })
        }
        request("/v1/catalogue-chunk", body.toString(), active)
        check(session?.userId == active.userId) { "Compte modifié" }
    }

    suspend fun publishCatalogueHead(profileId: String, kind: String, head: com.kovelyx.cloud.catalogues.CatalogueHead) {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val body = buildJsonObject {
            put("profileId", profileId); put("kind", kind); put("sha256", head.sha256)
            put("parts", head.parts); put("utf8Bytes", head.utf8Bytes); put("revision", head.revision)
        }
        request("/v1/catalogue-manifest", body.toString(), active)
        check(session?.userId == active.userId) { "Compte modifié" }
    }

    /** Read all pages, instead of silently truncating the library at 500 entries. */
    // Keep one bounded, session-scoped snapshot. A delta is committed only
    // after every page succeeds. Old Workers transparently return offset pages.
    private data class DeltaSnapshot(
        val session: Session, val profileId: String, val cursor: Long,
        val snapshot: SyncRows<JsonObject>, val started: TimeMark
    )
    private val syncReadMutex = Mutex()
    private var deltaSnapshot: DeltaSnapshot? = null
    private var batchSession: Session? = null

    suspend fun synchronizeAll(profileId: String, snapshotKind: String? = null, snapshotHash: String? = null, guard: () -> Unit = {}): List<JsonObject> = syncReadMutex.withLock {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")))
        require((snapshotKind == null && snapshotHash == null) ||
            (snapshotKind in setOf("collections", "layout") && snapshotHash?.matches(Regex("[a-f0-9]{64}")) == true))
        val catalogueQuery = if (snapshotKind == null) "" else "&snapshotKind=$snapshotKind&snapshotHash=$snapshotHash"
        var delta = snapshotKind == null
        val cached = deltaSnapshot?.takeIf {
            delta && it.session == active && it.profileId == profileId && it.started.elapsedNow() < 6.hours
        }
        if (delta && cached == null) deltaSnapshot = null
        var cursor = cached?.cursor ?: 0L
        val changed = mutableListOf<JsonObject>()
        val all = mutableListOf<JsonObject>()
        var offset = 0
        var profileCursor = if (snapshotKind == null) "start" else ""
        var resetOnce = false
        while (true) {
            kotlinx.coroutines.currentCoroutineContext().ensureActive()
            guard()
            check(session == active) { "Compte modifié" }
            val query = if (delta) "&mode=delta&since=$cursor" else ""
            val cursorQuery = if (profileCursor.isEmpty()) "" else "&profileCursor=$profileCursor"
            val response = httpRequestRaw(
                method = "GET", url = active.serverUrl + "/v1/sync?profileId=$profileId&offset=$offset&limit=25$catalogueQuery$query$cursorQuery",
                headers = mapOf("Authorization" to "Bearer ${active.bearerToken}"),
                body = "", followRedirects = false, maxResponseBodyBytes = 1048576
            )
            check(response.status == 200 && session == active) { "Kovelyx Cloud : synchronisation HTTP ${response.status} ou compte modifié" }
            kotlinx.coroutines.currentCoroutineContext().ensureActive()
            guard()
            val page = json.parseToJsonElement(response.body).jsonObject
            val values = checkNotNull(page["items"]) { "Page Cloudflare sans données" }.jsonArray
            check(values.size <= 25) { "Page Cloudflare trop grande" }
            val rows = values.map { it.jsonObject }
            val partial = page["partial"]?.jsonPrimitive?.let {
                check(!it.isString) { "Fin de page Cloudflare invalide" }
                checkNotNull(it.booleanOrNull) { "Fin de page Cloudflare invalide" }
            }
            if (delta && page["syncVersion"]?.jsonPrimitive?.intOrNull == 1) {
                if (page["reset"]?.jsonPrimitive?.booleanOrNull == true) {
                    check(!resetOnce) { "Curseur Cloudflare invalide" }
                    resetOnce = true
                    cursor = 0L
                    changed.clear()
                    deltaSnapshot = null
                    continue
                }
                val next = checkNotNull(page["nextSince"]?.jsonPrimitive?.longOrNull)
                var previous = cursor
                for (row in rows) {
                    val seq = checkNotNull(row["syncSeq"]?.jsonPrimitive?.longOrNull)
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
                check(session == active) { "Compte modifié" }
                val prior = if (resetOnce) null else cached
                if (changed.isEmpty() && prior != null) {
                    batchSession = active
                    return@withLock prior.snapshot.rows
                }
                fun key(row: JsonObject) = row.getValue("category").jsonPrimitive.content to row.getValue("itemKey").jsonPrimitive.content
                val merged = mergeSyncRows(prior?.snapshot, changed, ::key)
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                guard()
                check(session == active) { "Compte modifié" }
                deltaSnapshot = if (merged.lengths != null)
                    DeltaSnapshot(active, profileId, cursor, merged, prior?.started ?: TimeSource.Monotonic.markNow()) else null
                batchSession = active
                return@withLock merged.rows
            }
            if (delta) {
                check(page.containsKey("nextOffset")) { "Protocole Cloudflare inattendu" }
                delta = false
                deltaSnapshot = null
                batchSession = null
                changed.clear()
            }
            val rawOffset = checkNotNull(page["nextOffset"]) { "Fin de page Cloudflare indéterminée" }
            val next = if (rawOffset is kotlinx.serialization.json.JsonNull) null else
                checkNotNull(rawOffset.jsonPrimitive.intOrNull) { "Décalage Cloudflare invalide" }
            val cursorValue = page["nextCursor"]?.jsonPrimitive?.contentOrNull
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
            check(session == active) { "Compte modifié" }
            if (next == null) return@withLock all
            offset = next
        }
        @Suppress("UNREACHABLE_CODE")
        error("Pagination interrompue")
    }

    internal data class SyncWrite(val category: String, val key: String, val payload: JsonObject, val revision: Int)

    internal suspend fun writeSyncBatch(profileId: String, items: List<SyncWrite>, guard: () -> Unit) {
        if (items.isEmpty()) return
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        sendSyncBatches(items, guard) { chunk ->
            check(session == active) { "Compte modifié" }
            if (batchSession != active) {
                for (item in chunk) {
                    kotlinx.coroutines.currentCoroutineContext().ensureActive()
                    guard()
                    check(session == active) { "Compte modifié" }
                    writeSync(profileId, item.category, item.key, item.payload, item.revision)
                }
            } else {
                val body = buildJsonObject {
                    put("profileId", profileId)
                    put("items", JsonArray(chunk.map { item -> buildJsonObject {
                        put("category", item.category)
                        put("itemKey", item.key)
                        put("revision", item.revision)
                        put("deleted", false)
                        put("payload", item.payload)
                    } }))
                }
                val (reply, _) = request("/v1/sync-batch", body.toString(), active)
                check(session == active && json.parseToJsonElement(reply).jsonObject["written"]?.jsonPrimitive?.intOrNull == chunk.size) {
                    "Lot Cloudflare non confirmé"
                }
            }
        }
    }

    suspend fun synchronizeRaw(profileId: String): JsonObject {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}"))) { "Identifiant de profil invalide" }
        val response = httpRequestRaw(
            method = "GET", url = active.serverUrl + "/v1/sync?profileId=$profileId",
            headers = mapOf("Authorization" to "Bearer ${active.bearerToken}"),
            body = "", followRedirects = false, maxResponseBodyBytes = 1048576
        )
        check(response.status == 200) { "Kovelyx Cloud : synchronisation indisponible (HTTP ${response.status})" }
        return json.parseToJsonElement(response.body).jsonObject
    }

    private fun mediaPath(profileId: String, kind: String): String {
        require(profileId.matches(Regex("[a-fA-F0-9-]{36}")) && kind in setOf("avatar", "background"))
        return "/v1/profile-media?profileId=$profileId&kind=$kind"
    }

    suspend fun uploadProfileMedia(profileId: String, kind: String, expected: String?, image: com.kovelyx.cloud.media.ProfileImageBytes): String {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val response = httpRequestRaw("PUT", active.serverUrl + mediaPath(profileId, kind), mapOf(
            "Authorization" to "Bearer ${active.bearerToken}", "Origin" to active.serverUrl,
            "Content-Type" to image.mime, "If-Match" to (expected ?: "none"), "User-Agent" to "Kovelyx-Client"
        ), "", followRedirects = false, maxResponseBodyBytes = 4096, bodyBytes = image.bytes)
        check(response.status in 200..299) { "Le service d’images est indisponible ou doit être mis à jour (HTTP ${response.status})." }
        check(session?.userId == active.userId) { "Compte modifié" }
        return json.parseToJsonElement(response.body).jsonObject["version"]!!.jsonPrimitive.content
    }

    suspend fun downloadProfileMedia(profileId: String, kind: String, version: String): com.kovelyx.cloud.media.ProfileImageBytes {
        require(version.matches(Regex("[a-f0-9]{64}")))
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val response = httpRequestRaw("GET", active.serverUrl + mediaPath(profileId, kind) + "&version=$version",
            mapOf("Authorization" to "Bearer ${active.bearerToken}", "User-Agent" to "Kovelyx-Client"), "",
            followRedirects = false, maxResponseBodyBytes = com.kovelyx.cloud.media.MAX_PROFILE_MEDIA_BYTES)
        check(response.status == 200 && session?.userId == active.userId) { "Téléchargement d’image non confirmé" }
        val mime = response.headers.entries.firstOrNull { it.key.equals("Content-Type", true) }?.value?.substringBefore(';').orEmpty()
        return com.kovelyx.cloud.media.ProfileImageBytes(mime, response.bodyBytes)
    }

    suspend fun removeProfileMedia(profileId: String, kind: String, expected: String?) {
        val active = checkNotNull(session) { "Compte Kovelyx non connecté" }
        val response = httpRequestRaw("DELETE", active.serverUrl + mediaPath(profileId, kind), mapOf(
            "Authorization" to "Bearer ${active.bearerToken}", "Origin" to active.serverUrl,
            "If-Match" to (expected ?: "none"), "User-Agent" to "Kovelyx-Client"
        ), "", followRedirects = false, maxResponseBodyBytes = 4096)
        check(response.status in 200..299 && session?.userId == active.userId) { "Suppression d’image non confirmée" }
    }
}
