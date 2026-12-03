package com.kovelyx.app.features.addons

import com.kovelyx.cloud.addons.CloudAddon
import com.kovelyx.cloud.addons.AddonDefaultsPolicy
import com.kovelyx.cloud.addons.ADDON_DEFAULTS_VERSION
import com.kovelyx.cloud.addons.canonicalAddonManifestUrl
import com.kovelyx.app.features.profiles.ProfilePinCrypto
import kotlinx.atomicfu.locks.SynchronizedObject
import kotlinx.atomicfu.locks.synchronized
import com.kovelyx.cloud.addons.CloudAddonEngine
import com.kovelyx.cloud.addons.CloudAddonRow
import com.kovelyx.app.core.cloud.CloudflareAccountClient
import com.kovelyx.app.core.cloud.CloudflareDataSync
import com.kovelyx.app.core.sync.SyncClientIdentityStorage
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import co.touchlab.kermit.Logger
import com.kovelyx.app.core.sync.putSyncOriginClientId
import com.kovelyx.app.features.profiles.ProfileRepository
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.put
import nuvio.composeapp.generated.resources.*
import org.jetbrains.compose.resources.getString

@Serializable
private data class AddonRow(
    val url: String,
    val name: String? = null,
    val enabled: Boolean = true,
    @SerialName("sort_order") val sortOrder: Int = 0,
)

@Serializable
private data class AddonPushItem(
    val url: String,
    val name: String = "",
    val enabled: Boolean = true,
    @SerialName("sort_order") val sortOrder: Int = 0,
)

private const val ADDON_PUSH_DEBOUNCE_MS = 500L

object AddonRepository {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val log = Logger.withTag("AddonRepository")
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val _uiState = MutableStateFlow(AddonsUiState())
    val uiState: StateFlow<AddonsUiState> = _uiState.asStateFlow()

    private val cloudMutex = Mutex()
    private val localOutboxLock = SynchronizedObject()
    private val localStateLock = SynchronizedObject()
    private val defaultsPolicy = AddonDefaultsPolicy(ProfilePinCrypto::sha256Hex)
    private val cloudEngine = CloudAddonEngine(SyncClientIdentityStorage::loadCloudflareAddons,
        SyncClientIdentityStorage::saveCloudflareAddons, defaultsPolicy)

    private var initialized = false
    private var currentProfileId: Int = 1
    private val activeRefreshJobs = mutableMapOf<String, Job>()
    private val pushJobsByProfile = mutableMapOf<Int, Job>()

    fun initialize(): Unit = synchronized(localStateLock) {
        val effectiveProfileId = resolveEffectiveProfileId(ProfileRepository.activeProfileId)
        if (initialized && currentProfileId == effectiveProfileId) return@synchronized
        if (currentProfileId != effectiveProfileId) {
            cancelActiveRefreshes()
            _uiState.value = AddonsUiState()
        }
        initialized = true
        currentProfileId = effectiveProfileId
        log.d { "initialize() — loading local addons for profile $currentProfileId" }

        val originalUrls = dedupeManifestUrls(AddonStorage.loadInstalledAddonUrls(currentProfileId))
        val needsDefaults = !AddonStorage.defaultsInitialized(currentProfileId)
        val cleaned = originalUrls.map { CloudAddon(it) }.let { if (needsDefaults) defaultsPolicy.seed(it) else defaultsPolicy.clean(it) }
        val storedUrls = cleaned.map { it.url }
        if (needsDefaults || storedUrls != originalUrls) {
            AddonStorage.saveInstalledAddonUrls(currentProfileId, storedUrls)
            AddonStorage.markDefaultsInitialized(currentProfileId)
            AddonStorage.saveAddonNames(currentProfileId, AddonStorage.loadAddonNames(currentProfileId).filterKeys { !defaultsPolicy.retired(it) })
            AddonStorage.saveAddonEnabledStates(currentProfileId, AddonStorage.loadAddonEnabledStates(currentProfileId).filterKeys { !defaultsPolicy.retired(it) })
        }
        val enabledByUrl = loadLocalEnabledStates()
        val namesByUrl = AddonStorage.loadAddonNames(currentProfileId).mapKeys { canonicalAddonManifestUrl(it.key) }
        log.d { "initialize() — local addon count: ${storedUrls.size}" }
        if (storedUrls.isEmpty()) {
            _uiState.value = AddonsUiState()
            return@synchronized
        }

        val existingByUrl = _uiState.value.addons.associateBy(ManagedAddon::manifestUrl)
        _uiState.value = AddonsUiState(
            addons = storedUrls.map { manifestUrl ->
                existingByUrl[manifestUrl].toPendingAddon(
                    manifestUrl = manifestUrl,
                    enabled = enabledByUrl[manifestUrl],
                    userSetName = namesByUrl[manifestUrl],
                )
            },
        )

        storedUrls.forEach { manifestUrl ->
            val existing = existingByUrl[manifestUrl]
            val addon = _uiState.value.addons.firstOrNull { it.manifestUrl == manifestUrl }
            if (addon?.enabled == true && (existing == null || (addon.manifest == null && !addon.isRefreshing))) {
                refreshAddon(manifestUrl)
            }
        }
    }

    fun onProfileChanged(profileId: Int): Unit = synchronized(localStateLock) {
        val effectiveProfileId = resolveEffectiveProfileId(profileId)
        if (effectiveProfileId == currentProfileId && initialized) return@synchronized
        cancelActiveRefreshes()
        currentProfileId = effectiveProfileId
        initialized = false
        _uiState.value = AddonsUiState()
    }

    fun clearLocalState(): Unit = synchronized(localStateLock) {
        cancelActiveRefreshes()
        pushJobsByProfile.values.forEach(Job::cancel)
        pushJobsByProfile.clear()
        currentProfileId = 1
        initialized = false
        _uiState.value = AddonsUiState()
    }

    /** A newly allocated slot must not inherit a deleted profile's installed addons. */
    internal fun resetUnusedProfileSlot(profileId: Int, owner: String?): Unit = synchronized(localStateLock) {
        AddonStorage.saveInstalledAddonUrls(profileId, defaultsPolicy.seed(emptyList()).map { it.url })
        AddonStorage.saveAddonNames(profileId, emptyMap())
        AddonStorage.saveAddonEnabledStates(profileId, emptyMap())
        AddonStorage.markDefaultsInitialized(profileId)
        if (!owner.isNullOrBlank()) synchronized(localOutboxLock) {
            SyncClientIdentityStorage.saveCloudflareAddons("$owner.local-addon-edit.$profileId", "")
        }
        if (currentProfileId == profileId) {
            cancelActiveRefreshes()
            initialized = false
            _uiState.value = AddonsUiState()
        }
    }

    suspend fun pullFromServer(profileId: Int) {
        if (ProfileRepository.activeProfileId != profileId) return
        onProfileChanged(profileId)
        initialize()
        if (CloudflareAccountClient.enabled && CloudflareAccountClient.currentSession != null) synchronizeCloudAddons(expectedActiveId = profileId)
    }

    suspend fun awaitManifestsLoaded() {
        if (_uiState.value.addons.isEmpty()) return
        uiState.first { state ->
            state.addons.isEmpty() ||
                state.addons.any { it.manifest != null } ||
                state.addons.none { it.isRefreshing }
        }
    }

    suspend fun addAddon(rawUrl: String): AddAddonResult {
        if (isUsingPrimaryAddonsFromSecondaryProfile()) {
            return AddAddonResult.Error(getString(Res.string.profile_primary_addons_required))
        }
        initialize()
        val targetProfileId = ProfileRepository.activeProfileId
        val targetEffectiveId = currentProfileId
        val targetCloudId = ProfileRepository.state.value.profiles.singleOrNull { it.profileIndex == targetEffectiveId }?.id
        val targetOwner = CloudflareAccountClient.currentSession?.userId
        log.i { "addAddon() — installation demandée (URL non journalisée)" }
        val manifestUrl = try {
            normalizeManifestUrl(rawUrl)
        } catch (error: IllegalArgumentException) {
            return AddAddonResult.Error(error.message ?: getString(Res.string.addon_invalid_url))
        }

        if (_uiState.value.addons.any { it.manifestUrl == manifestUrl }) {
            return AddAddonResult.Error(getString(Res.string.addon_already_installed))
        }

        val manifest = try {
            withContext(Dispatchers.Default) {
                val payload = fetchAddonResponseText(manifestUrl)
                AddonManifestParser.parse(
                    manifestUrl = manifestUrl,
                    payload = payload,
                )
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            return AddAddonResult.Error(error.message ?: getString(Res.string.addon_load_manifest_failed))
        }

        return synchronized(localStateLock) {
        if (ProfileRepository.activeProfileId != targetProfileId || currentProfileId != targetEffectiveId ||
            resolveEffectiveProfileId(targetProfileId) != targetEffectiveId ||
            ProfileRepository.state.value.profiles.singleOrNull { it.profileIndex == targetEffectiveId }?.id != targetCloudId ||
            CloudflareAccountClient.currentSession?.userId != targetOwner) {
            return@synchronized AddAddonResult.Error("Profil modifié pendant l'installation. Réessayez sur le profil souhaité.")
        }
        if (_uiState.value.addons.any { it.manifestUrl == manifestUrl }) return@synchronized AddAddonResult.Success(manifest)
        _uiState.update { current ->
            current.copy(
                addons = current.addons + ManagedAddon(
                    manifestUrl = manifestUrl,
                    manifest = manifest,
                    isRefreshing = false,
                    errorMessage = null,
                ),
            )
        }
        persist()
        pushToServer()
        AddAddonResult.Success(manifest)
        }
    }

    fun removeAddon(manifestUrl: String): Unit = synchronized(localStateLock) {
        initialize()
        if (isUsingPrimaryAddonsFromSecondaryProfile()) return@synchronized
        log.i { "removeAddon() — suppression demandée (URL non journalisée)" }
        var changed = false
        _uiState.update { current ->
            val updatedAddons = current.addons.filterNot { it.manifestUrl == manifestUrl }
            changed = updatedAddons.size != current.addons.size
            if (changed) current.copy(addons = updatedAddons) else current
        }
        if (!changed) return@synchronized
        persist()
        pushToServer()
    }

    fun moveAddon(fromIndex: Int, toIndex: Int): Unit = synchronized(localStateLock) {
        initialize()
        if (isUsingPrimaryAddonsFromSecondaryProfile()) return@synchronized
        var changed = false
        _uiState.update { current ->
            val addons = current.addons
            if (
                fromIndex !in addons.indices ||
                toIndex !in addons.indices ||
                fromIndex == toIndex
            ) {
                return@update current
            }

            val reordered = addons.toMutableList()
            val movingAddon = reordered.removeAt(fromIndex)
            reordered.add(toIndex, movingAddon)
            changed = true
            current.copy(addons = reordered)
        }
        if (!changed) return@synchronized
        persist()
        pushToServer()
    }

    fun setAddonEnabled(manifestUrl: String, enabled: Boolean): Unit = synchronized(localStateLock) {
        initialize()
        if (isUsingPrimaryAddonsFromSecondaryProfile()) return@synchronized
        var shouldRefresh = false
        var changed = false
        _uiState.update { current ->
            current.copy(
                addons = current.addons.map { addon ->
                    if (addon.manifestUrl != manifestUrl || addon.enabled == enabled) {
                        addon
                    } else {
                        changed = true
                        shouldRefresh = enabled && addon.manifest == null && !addon.isRefreshing
                        addon.copy(enabled = enabled)
                    }
                },
            )
        }
        if (!changed) return@synchronized
        persist()
        pushToServer()
        if (shouldRefresh) {
            refreshAddon(manifestUrl)
        }
    }

    fun refreshAll() {
        _uiState.value.addons.filter { it.enabled }.distinctBy { it.manifestUrl }.forEach { addon ->
            refreshAddon(
                manifestUrl = addon.manifestUrl,
                forceRefresh = true,
            )
        }
    }

    fun refreshAddon(
        manifestUrl: String,
        forceRefresh: Boolean = false,
    ) {
        val existingJob = activeRefreshJobs[manifestUrl]
        if (existingJob?.isActive == true) return

        val refreshProfileId = currentProfileId
        val refreshOwner = CloudflareAccountClient.currentSession?.userId
        markRefreshing(manifestUrl)
        var refreshJob: Job? = null
        refreshJob = scope.launch {
            try {
                val result = runCatching {
                    val payload = fetchAddonResponseText(
                        url = manifestUrl,
                        forceRefresh = forceRefresh,
                    )
                    AddonManifestParser.parse(
                        manifestUrl = manifestUrl,
                        payload = payload,
                    )
                }

                if (refreshProfileId != currentProfileId || refreshOwner != CloudflareAccountClient.currentSession?.userId ||
                    resolveEffectiveProfileId(ProfileRepository.activeProfileId) != refreshProfileId) return@launch
                _uiState.update { current ->
                    current.copy(
                        addons = current.addons.map { addon ->
                            if (addon.manifestUrl != manifestUrl) {
                                addon
                            } else {
                                result.fold(
                                    onSuccess = { manifest ->
                                        addon.copy(
                                            manifest = manifest,
                                            isRefreshing = false,
                                            errorMessage = null,
                                        )
                                    },
                                    onFailure = { error ->
                                        addon.copy(
                                            isRefreshing = false,
                                            errorMessage = error.message ?: getString(Res.string.addon_load_manifest_failed),
                                        )
                                    },
                                )
                            }
                        },
                    )
                }
            } finally {
                if (activeRefreshJobs[manifestUrl] === refreshJob) {
                    activeRefreshJobs.remove(manifestUrl)
                }
            }
        }
        activeRefreshJobs[manifestUrl] = refreshJob
    }

    private data class AddonSyncRequest(val owner: String, val activeId: Int)
    private val addonRequests = Channel<AddonSyncRequest>(Channel.CONFLATED)

    init {
        scope.launch {
            for (request in addonRequests) {
                delay(ADDON_PUSH_DEBOUNCE_MS)
                if (CloudflareAccountClient.currentSession?.userId != request.owner ||
                    ProfileRepository.activeProfileId != request.activeId) continue
                try {
                    synchronizeCloudAddons(expectedActiveId = request.activeId, expectedOwner = request.owner)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    // The durable marker remains; the existing quota-aware worker retries.
                    CloudflareDataSync.request(request.activeId)
                }
            }
        }
    }

    /** Dedicated sync on addon edits and opening the addon settings. */
    fun requestCloudAddonSync() {
        val account = CloudflareAccountClient.currentSession ?: return
        addonRequests.trySend(AddonSyncRequest(account.userId, ProfileRepository.activeProfileId))
    }

    private fun pushToServer() {
        if (CloudflareAccountClient.enabled) {
            CloudflareAccountClient.currentSession?.let { account ->
                val key = "${account.userId}.local-addon-edit.$currentProfileId"
                synchronized(localOutboxLock) {
                    val profile = ProfileRepository.state.value.profiles.singleOrNull { it.profileIndex == currentProfileId }
                    val token = kotlin.random.Random.nextLong().toString()
                    SyncClientIdentityStorage.saveCloudflareAddons(key, profile?.id?.takeIf { it.matches(Regex("[a-fA-F0-9-]{36}")) }?.let { "$it:$token" } ?: token)
                }
            }
            requestCloudAddonSync()
            return
        }
    }

    /** Shares exact manifest URLs (including personal configuration), order and enabled flags. */
    suspend fun synchronizeCloudAddons(
        knownProfileId: String? = null,
        knownRows: List<kotlinx.serialization.json.JsonObject>? = null,
        expectedActiveId: Int = ProfileRepository.activeProfileId,
        expectedOwner: String? = CloudflareAccountClient.currentSession?.userId,
    ): Unit = cloudMutex.withLock {
        val account = CloudflareAccountClient.currentSession ?: error("Compte Kovelyx non connecté")
        val activeId = ProfileRepository.activeProfileId
        check(activeId == expectedActiveId && account.userId == expectedOwner) { "Compte ou profil modifié" }
        initialize()
        val effectiveId = resolveEffectiveProfileId(activeId)
        check(currentProfileId == effectiveId) { "Profil d'extensions modifié" }
        val uuid = ProfileRepository.state.value.profiles.singleOrNull { it.profileIndex == effectiveId }?.id
            ?.takeIf { it.matches(Regex("[a-fA-F0-9-]{36}")) } ?: error("Profil Cloudflare non lié")
        fun snapshot() = _uiState.value.addons.map {
            CloudAddon(it.manifestUrl, it.userSetName.orEmpty(), it.enabled)
        }
        val captured = synchronized(localStateLock) { snapshot() }
        var expected = captured
        val pendingKey = "${account.userId}.local-addon-edit.$effectiveId"
        val pending = synchronized(localOutboxLock) { SyncClientIdentityStorage.loadCloudflareAddons(pendingKey).orEmpty() }
        if (pending.isNotEmpty() && (':' !in pending || pending.substringBefore(':') == uuid)) cloudEngine.edited("${account.userId}.$uuid", captured)
        fun valid() = CloudflareAccountClient.currentSession?.userId == account.userId &&
            ProfileRepository.activeProfileId == activeId && currentProfileId == effectiveId &&
            resolveEffectiveProfileId(activeId) == effectiveId &&
            ProfileRepository.state.value.profiles.singleOrNull { it.id == uuid }?.profileIndex == effectiveId
        val row = (if (knownProfileId == uuid && knownRows != null) knownRows else CloudflareAccountClient.synchronizeAll(uuid)).firstOrNull {
            it["category"]?.jsonPrimitive?.content == "addons" && it["itemKey"]?.jsonPrimitive?.content == "installed"
        }
        val remote = row?.let {
            val items = if (it["deleted"]?.jsonPrimitive?.booleanOrNull == true) emptyList() else
                json.decodeFromJsonElement<List<CloudAddon>>(checkNotNull(it["payload"]?.jsonObject?.get("items")))
            CloudAddonRow(it["revision"]?.jsonPrimitive?.intOrNull ?: 0, items,
                it["payload"]?.jsonObject?.get("defaultsVersion")?.jsonPrimitive?.intOrNull ?: 0)
        }
        check(valid()) { "Compte ou profil modifié" }
        val synchronizedSuccessfully = cloudEngine.synchronize("${account.userId}.$uuid", captured, remote, write = { items, revision ->
            check(valid()) { "Compte ou profil modifié" }
            val payload = buildJsonObject { put("items", json.encodeToJsonElement(items)); put("defaultsVersion", ADDON_DEFAULTS_VERSION) }
            require(payload.toString().length <= 32000) { "Configuration des extensions trop volumineuse" }
            CloudflareAccountClient.writeSync(uuid, "addons", "installed", payload, revision)
        }, apply = { items -> synchronized(localStateLock) {
            if (!valid() || snapshot() != expected) false else {
                if (items != expected) {
                    cancelActiveRefreshes()
                    val existing = _uiState.value.addons.associateBy { it.manifestUrl }
                    _uiState.value = AddonsUiState(addons = items.map { item ->
                        existing[item.url].toPendingAddon(item.url, item.name, item.enabled)
                    })
                    persist()
                    expected = items
                    items.filter { it.enabled }.forEach { refreshAddon(it.url) }
                }
                true
            }
        } })
        check(synchronizedSuccessfully) { "Extensions modifiées pendant la synchronisation ; nouvelle tentative" }
        synchronized(localOutboxLock) {
            if (SyncClientIdentityStorage.loadCloudflareAddons(pendingKey).orEmpty() == pending)
                SyncClientIdentityStorage.saveCloudflareAddons(pendingKey, "")
        }
    }

    private fun markRefreshing(manifestUrl: String) {
        _uiState.update { current ->
            current.copy(
                addons = current.addons.map { addon ->
                    if (addon.manifestUrl == manifestUrl) {
                        addon.copy(
                            isRefreshing = true,
                            errorMessage = null,
                        )
                    } else {
                        addon
                    }
                },
            )
        }
    }

    private fun persist() {
        val addons = _uiState.value.addons
        AddonStorage.saveInstalledAddonUrls(
            currentProfileId,
            dedupeManifestUrls(addons.map { it.manifestUrl }),
        )
        AddonStorage.saveAddonNames(currentProfileId, addons.mapNotNull { addon ->
            addon.userSetName?.let { addon.manifestUrl to it }
        }.toMap())
        AddonStorage.saveAddonEnabledStates(
            currentProfileId,
            addons.associate { it.manifestUrl to it.enabled },
        )
    }

    private fun loadLocalEnabledStates(): Map<String, Boolean> =
        AddonStorage.loadAddonEnabledStates(currentProfileId)
            .mapKeys { (url, _) -> canonicalAddonManifestUrl(url) }

    private fun cancelActiveRefreshes() {
        activeRefreshJobs.values.forEach(Job::cancel)
        activeRefreshJobs.clear()
    }

    private fun resolveEffectiveProfileId(profileId: Int): Int {
        val active = ProfileRepository.state.value.activeProfile
        return if (active != null && active.profileIndex != 1 && active.usesPrimaryAddons) 1 else profileId
    }

    private fun isUsingPrimaryAddonsFromSecondaryProfile(): Boolean {
        val active = ProfileRepository.state.value.activeProfile
        return active != null && active.profileIndex != 1 && active.usesPrimaryAddons
    }
}

private fun ManagedAddon?.toPendingAddon(
    manifestUrl: String,
    userSetName: String? = null,
    enabled: Boolean? = null,
): ManagedAddon =
    when {
        this == null -> ManagedAddon(
            manifestUrl = manifestUrl,
            isRefreshing = enabled ?: true,
            userSetName = userSetName,
            enabled = enabled ?: true,
        )
        manifest != null -> copy(
            manifestUrl = manifestUrl,
            isRefreshing = false,
            userSetName = userSetName ?: this.userSetName,
            enabled = enabled ?: this.enabled,
        )
        isRefreshing -> copy(
            manifestUrl = manifestUrl,
            userSetName = userSetName ?: this.userSetName,
            enabled = enabled ?: this.enabled,
        )
        else -> copy(
            manifestUrl = manifestUrl,
            isRefreshing = enabled ?: this.enabled,
            errorMessage = null,
            userSetName = userSetName ?: this.userSetName,
            enabled = enabled ?: this.enabled,
        )
    }

private fun dedupeManifestUrls(urls: List<String>): List<String> =
    urls.map(::canonicalAddonManifestUrl).distinct()

private fun ensureManifestSuffix(url: String): String {
    val path = url.substringBefore("?").trimEnd('/')
    val query = url.substringAfter("?", "")
    val withSuffix = if (path.endsWith("/manifest.json")) path else "$path/manifest.json"
    val manifestUrl = if (query.isEmpty()) withSuffix else "$withSuffix?$query"
    return manifestUrl.encodeUnsafeHttpUrlCharacters()
}

private fun normalizeManifestUrl(rawUrl: String): String {
    val trimmed = rawUrl.trim()
    require(trimmed.isNotEmpty()) { runBlocking { getString(Res.string.addons_error_enter_url) } }

    val normalizedScheme = when {
        trimmed.startsWith("http://") || trimmed.startsWith("https://") -> trimmed
        trimmed.startsWith("stremio://") -> "https://${trimmed.removePrefix("stremio://")}"
        else -> "https://$trimmed"
    }

    require(!AddonDefaultsPolicy(ProfilePinCrypto::sha256Hex).retired(normalizedScheme)) { "Cette extension de métadonnées a été retirée de Kovelyx." }
    val withoutFragment = normalizedScheme.substringBefore("#")
    val query = withoutFragment.substringAfter("?", "")
    val path = withoutFragment.substringBefore("?").trimEnd('/')
    val manifestPath = if (path.endsWith("/manifest.json")) {
        path
    } else {
        "$path/manifest.json"
    }

    val manifestUrl = if (query.isEmpty()) manifestPath else "$manifestPath?$query"
    return manifestUrl.encodeUnsafeHttpUrlCharacters()
}
