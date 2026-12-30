package com.kovelyx.app.features.profiles

import co.touchlab.kermit.Logger
import com.kovelyx.app.core.cloud.CloudflareProfileMediaSync
import com.kovelyx.app.core.cloud.CloudflareAccountClient
import com.kovelyx.app.core.cloud.CloudUnavailableException
import com.kovelyx.app.core.auth.AuthRepository
import com.kovelyx.app.core.auth.AuthState
import com.kovelyx.app.core.auth.isAnonymous
import com.kovelyx.app.core.poster.CustomPosterUrlRepository
import com.kovelyx.app.core.sync.ProfileSettingsSync
import com.kovelyx.app.core.sync.putSyncOriginClientId
import com.kovelyx.app.core.tracking.ensureTrackingProvidersRegistered
import com.kovelyx.app.features.addons.AddonRepository
import com.kovelyx.app.features.collection.CollectionMobileSettingsRepository
import com.kovelyx.app.features.collection.CollectionRepository
import com.kovelyx.app.features.downloads.DownloadsRepository
import com.kovelyx.app.features.details.MetaScreenSettingsRepository
import com.kovelyx.app.features.home.HomeCatalogSettingsRepository
import com.kovelyx.app.features.home.HomeRepository
import com.kovelyx.app.core.ui.CardDepthStyleRepository
import com.kovelyx.app.core.ui.PosterCardStyleRepository
import com.kovelyx.app.features.library.LibraryRepository
import com.kovelyx.app.features.library.LibraryDisplaySettingsRepository
import com.kovelyx.app.features.mdblist.MdbListSettingsRepository
import com.kovelyx.app.features.notifications.EpisodeReleaseNotificationsRepository
import com.kovelyx.app.features.p2p.P2pSettingsRepository
import com.kovelyx.app.features.player.PlayerSettingsRepository
import com.kovelyx.app.features.plugins.PluginRepository
import com.kovelyx.app.features.search.SearchHistoryRepository
import com.kovelyx.app.features.search.SearchRepository
import com.kovelyx.app.features.servers.ServerRepository
import com.kovelyx.app.features.settings.ThemeSettingsRepository
import com.kovelyx.app.features.streams.StreamBadgeSettingsRepository
import com.kovelyx.app.features.tracking.TrackingProviderRegistry
import com.kovelyx.app.features.tracking.TrackingSettingsRepository
import com.kovelyx.app.features.tmdb.TmdbSettingsRepository
import com.kovelyx.app.features.watched.WatchedRepository
import com.kovelyx.app.features.watchprogress.ContinueWatchingPreferencesRepository
import com.kovelyx.app.features.watchprogress.WatchProgressRepository
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.put
import nuvio.composeapp.generated.resources.*
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.getString

@Serializable
private data class StoredProfilePayload(
    val userId: String,
    val activeProfileIndex: Int = 1,
    val hasEverSelectedProfile: Boolean = false,
    val rememberLastProfileEnabled: Boolean = false,
    val fixedStartupProfileKey: String? = null,
    val profiles: List<NuvioProfile> = emptyList(),
)

object ProfileRepository {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val log = Logger.withTag("ProfileRepository")
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val profileSwitchMutex = Mutex()
    private fun localizedString(resource: StringResource): String = runBlocking { getString(resource) }

    private val _state = MutableStateFlow(ProfileState())
    val state: StateFlow<ProfileState> = _state.asStateFlow()

    private var activeProfileIndex: Int = 1
    private var loadedCacheForUserId: String? = null

    val activeProfileId: Int get() = activeProfileIndex

    fun setRememberLastProfileEnabled(enabled: Boolean) {
        _state.value = _state.value.copy(
            rememberLastProfileEnabled = enabled,
            fixedStartupProfileKey = if (enabled) null else _state.value.fixedStartupProfileKey,
        )
        persist()
    }

    fun setFixedStartupProfileEnabled(enabled: Boolean) {
        val active = _state.value.activeProfile
        if (enabled && active == null) return
        _state.value = _state.value.copy(
            fixedStartupProfileKey = if (enabled) active?.deviceStartupKey() else null,
            rememberLastProfileEnabled = if (enabled) false else _state.value.rememberLastProfileEnabled,
        )
        persist()
    }

    fun setFixedStartupProfileFor(profile: NuvioProfile, enabled: Boolean) {
        val current = _state.value
        val updated = current.withFixedStartupProfileFor(profile, enabled)
        if (updated != current) {
            _state.value = updated
            persist()
        }
    }

    private fun clearRetiredStartupProfile(profileIndex: Int) {
        val profile = _state.value.profiles.firstOrNull { it.profileIndex == profileIndex } ?: return
        if (_state.value.fixedStartupProfileKey == profile.deviceStartupKey()) {
            _state.value = _state.value.copy(fixedStartupProfileKey = null)
        }
    }

    /** Only for a newly allocated slot, never for a currently existing profile. */
    private fun resetUnusedWatchSlot(profileIndex: Int) {
        check(_state.value.profiles.none { it.profileIndex == profileIndex })
        com.kovelyx.app.features.library.LibraryStorage.savePayload(profileIndex, "")
        com.kovelyx.app.features.watchprogress.WatchProgressStorage.savePayload(profileIndex, "")
        com.kovelyx.app.features.watched.WatchedStorage.savePayload(profileIndex, "")
        com.kovelyx.app.features.addons.AddonRepository.resetUnusedProfileSlot(
            profileIndex, (AuthRepository.state.value as? AuthState.Authenticated)?.userId
        )
    }

    fun loadCachedProfiles(): Boolean {
        val stored = decodeStoredPayload() ?: return false
        loadedCacheForUserId = stored.userId
        applyStoredPayload(stored)
        ThemeSettingsRepository.onProfileChanged()
        return _state.value.profiles.isNotEmpty()
    }

    fun ensureLoaded(userId: String) {
        if (loadedCacheForUserId == userId && _state.value.isLoaded) return

        val stored = decodeStoredPayload()
        loadedCacheForUserId = userId
        if (stored == null) {
            _state.value = ProfileState()
            activeProfileIndex = 1
            return
        }

        if (stored.userId != userId) {
            _state.value = ProfileState()
            activeProfileIndex = 1
            return
        }

        applyStoredPayload(stored)
    }

    fun clearInMemory() {
        loadedCacheForUserId = null
        activeProfileIndex = 1
        _state.value = ProfileState()
    }

    /**
     * Importation non destructive des noms/IDs D1.
     * Les collections et préférences locales restent intactes et les listes
     * déjà présentes ne sont jamais remplacées automatiquement.
     */
    private suspend fun pullCloudflareProfilesWithoutOverwritingLocalData() {
        val account = AuthRepository.state.value as? AuthState.Authenticated ?: return
        if (account.isAnonymous) {
            _state.value = _state.value.copy(isLoaded = true)
            return
        }
        try {
            val data = CloudflareAccountClient.accountProfiles()
            check((AuthRepository.state.value as? AuthState.Authenticated)?.userId == account.userId) { "Compte modifié" }
            val pinFlags = data["profiles"]?.jsonArray.orEmpty().mapNotNull { element ->
                val record = element.jsonObject
                val id = record["id"]?.jsonPrimitive?.content ?: return@mapNotNull null
                val enabled = record["pinEnabled"]?.jsonPrimitive?.content
                    ?.toBooleanStrictOrNull() ?: return@mapNotNull null
                id to enabled
            }.toMap()
            val remote = data["profiles"]?.jsonArray.orEmpty()
                .take(MAX_PROFILES)
                .mapIndexedNotNull { index, item ->
                    val profile = item.jsonObject
                    val id = profile["id"]?.jsonPrimitive?.content.orEmpty()
                    val name = profile["displayName"]?.jsonPrimitive?.content.orEmpty()
                    if (id.length != 36 || name.isBlank()) null else NuvioProfile(
                        id = id,
                        userId = account.userId,
                        profileIndex = index + 1,
                        name = name,
                        pinEnabled = pinFlags[id] ?: false,
                    )
                }
            if (_state.value.profiles.isNotEmpty()) {
                // Attach cloud UUIDs and remote names without replacing the local
                // avatar, background, library, watch history or user preferences.
                val original = _state.value.profiles.toMutableList()
                remote.forEach { incoming ->
                    val linked = original.withIndex().filter { it.value.id == incoming.id }
                    if (linked.size > 1) return@forEach
                    val nameMatches = original.withIndex().filter {
                        it.value.id.isBlank() && it.value.name.equals(incoming.name, ignoreCase = true)
                    }
                    val matchIndex = linked.singleOrNull()?.index ?: nameMatches.singleOrNull()
                        ?.takeIf { remote.count { p -> p.name.equals(incoming.name, ignoreCase = true) } == 1 }
                        ?.index ?: -1
                    if (matchIndex >= 0) {
                        original[matchIndex] = original[matchIndex].copy(
                            id = incoming.id, userId = account.userId, name = incoming.name,
                            pinEnabled = pinFlags[incoming.id] ?: original[matchIndex].pinEnabled
                        )
                    } else {
                        // An unmatched remote UUID must never inherit another local slot's history.
                        val freeIndex = (1..MAX_PROFILES).firstOrNull { candidate ->
                            original.none { it.profileIndex == candidate }
                        } ?: return@forEach
                        resetUnusedWatchSlot(freeIndex)
                        original += incoming.copy(profileIndex = freeIndex)
                    }
                }
                val merged = CloudflareProfileMediaSync.synchronize(original.sortedBy { it.profileIndex })
                check((AuthRepository.state.value as? AuthState.Authenticated)?.userId == account.userId) { "Compte modifié" }
                val active = merged.firstOrNull { it.profileIndex == activeProfileIndex }
                    ?: merged.firstOrNull()
                _state.value = _state.value.copy(
                    profiles = merged, isLoaded = true, activeProfile = active
                )
                persist()
                return
            }
            val withMedia = CloudflareProfileMediaSync.synchronize(remote)
            check((AuthRepository.state.value as? AuthState.Authenticated)?.userId == account.userId) { "Compte modifié" }
            _state.value = _state.value.copy(
                profiles = withMedia,
                isLoaded = true,
                activeProfile = withMedia.firstOrNull(),
            )
            withMedia.firstOrNull()?.let {
                activeProfileIndex = it.profileIndex
                persist()
            }
        } catch (error: Throwable) {
            log.e(error) { "Impossible de lire les profils Kovelyx Cloudflare : données locales préservées" }
            _state.value = _state.value.copy(isLoaded = true)
        }
    }

    internal suspend fun syncCloudflareProfileImages(reportFailure: Boolean = false): Boolean {
        if (!CloudflareAccountClient.enabled) return true
        val owner = (AuthRepository.state.value as? AuthState.Authenticated)?.userId ?: return true
        try {
            // Never merge by an empty or ambiguous cloud ID during profile setup.
            val snapshot = _state.value.profiles
            val captured = snapshot.filter { profile ->
                profile.userId == owner && profile.id.isNotBlank() &&
                    snapshot.count { it.id == profile.id } == 1
            }
            if (captured.isEmpty()) return true
            var mediaFailure: Exception? = null
            val images = CloudflareProfileMediaSync.synchronize(captured, onFailure = { mediaFailure = it })
            val beforeById = captured.associateBy { it.id }
            if ((AuthRepository.state.value as? AuthState.Authenticated)?.userId != owner) return false
            val byId = images.associateBy { it.id }
            val merged = _state.value.profiles.map { current ->
                val image = byId[current.id]
                val before = beforeById[current.id]
                if (image == null || before == null || current.userId != owner ||
                    current.profileIndex != before.profileIndex) current else current.copy(
                    avatarUrl = if (current.avatarUrl == before.avatarUrl) image.avatarUrl else current.avatarUrl,
                    profileBackgroundUrl = if (current.profileBackgroundUrl == before.profileBackgroundUrl) image.profileBackgroundUrl else current.profileBackgroundUrl)
            }
            if (merged != _state.value.profiles) {
                _state.value = _state.value.copy(profiles = merged, activeProfile = merged.firstOrNull { it.profileIndex == activeProfileIndex })
                persist()
            }
            if (mediaFailure != null && reportFailure) com.kovelyx.app.core.ui.KovelyxToastController.show(
                getString(Res.string.profile_media_sync_pending, mediaFailure?.message.orEmpty()), durationMillis = 6000L)
            return mediaFailure == null
        } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
        catch (error: Exception) {
            log.w(error) { "Images Cloudflare différées ; profils locaux conservés" }
            if (reportFailure) com.kovelyx.app.core.ui.KovelyxToastController.show(
                getString(Res.string.profile_media_sync_pending, error.message.orEmpty()), durationMillis = 6000L)
            return false
        }
    }

    suspend fun pullProfiles() {
        if (CloudflareAccountClient.enabled) {
            pullCloudflareProfilesWithoutOverwritingLocalData()
        } else if (!_state.value.isLoaded) {
            _state.value = _state.value.copy(isLoaded = true)
        }
    }

    /** Switch the complete local workspace before Cloudflare synchronization. */
    suspend fun switchToProfile(profileIndex: Int) = profileSwitchMutex.withLock {
        require(_state.value.profiles.any { it.profileIndex == profileIndex }) {
            "Profil Kovelyx introuvable"
        }
        if (activeProfileIndex != profileIndex || !_state.value.hasEverSelectedProfile) selectProfile(profileIndex)
    }

    private fun selectProfile(profileIndex: Int) {
        activeProfileIndex = profileIndex
        com.kovelyx.app.features.cloud.CloudLibraryRepository.onProfileChanged()
        com.kovelyx.app.features.debrid.DebridSettingsRepository.onProfileChanged()
        CustomPosterUrlRepository.onProfileChanged()
        val selectedProfile = _state.value.profiles.find { it.profileIndex == profileIndex }
        _state.value = _state.value.copy(
            activeProfile = selectedProfile,
            hasEverSelectedProfile = selectedProfile != null || _state.value.hasEverSelectedProfile,
        )
        persist()
        WatchedRepository.onProfileChanged(profileIndex)
        TrackingSettingsRepository.onProfileChanged()
        ensureTrackingProvidersRegistered()
        TrackingProviderRegistry.onProfileChanged()
        LibraryRepository.onProfileChanged(profileIndex)
        LibraryDisplaySettingsRepository.onProfileChanged()
        WatchProgressRepository.onProfileChanged(profileIndex)
        AddonRepository.onProfileChanged(profileIndex)
        if (com.kovelyx.app.core.build.AppFeaturePolicy.pluginsEnabled) {
            PluginRepository.onProfileChanged(profileIndex)
        }
        ThemeSettingsRepository.onProfileChanged()
        PosterCardStyleRepository.onProfileChanged()
        CardDepthStyleRepository.onProfileChanged()
        PlayerSettingsRepository.onProfileChanged()
        StreamBadgeSettingsRepository.onProfileChanged()
        P2pSettingsRepository.onProfileChanged()
        HomeCatalogSettingsRepository.onProfileChanged()
        HomeRepository.clear()
        MetaScreenSettingsRepository.onProfileChanged()
        com.kovelyx.app.features.shuffle.EpisodeShuffleRepository.onProfileChanged()
        ContinueWatchingPreferencesRepository.onProfileChanged()
        com.kovelyx.app.features.watchprogress.ContinueWatchingEnrichmentCache.onProfileChanged()
        EpisodeReleaseNotificationsRepository.onProfileChanged()
        TmdbSettingsRepository.onProfileChanged()
        MdbListSettingsRepository.onProfileChanged()
        SearchHistoryRepository.onProfileChanged()
        SearchRepository.reset()
        CollectionRepository.onProfileChanged()
        CollectionMobileSettingsRepository.onProfileChanged()
        DownloadsRepository.onProfileChanged()
        ServerRepository.onProfileChanged()
        ProfileSettingsSync.onProfileChanged()
    }

    suspend fun pushProfiles(profiles: List<ProfilePushPayload>) {
        val owner = (AuthRepository.state.value as? AuthState.Authenticated)?.userId.orEmpty()
        if (owner.isNotBlank()) {
            profiles.forEach { item ->
                ProfileLocalImages.saveImage(
                    owner, item.profileIndex, false,
                    item.avatarUrl?.takeIf(ProfileLocalImages::isManagedUri),
                )
                ProfileLocalImages.saveImage(
                    owner, item.profileIndex, true,
                    item.profileBackgroundUrl?.takeIf(ProfileLocalImages::isManagedUri),
                )
            }
        }
        if (AuthRepository.state.value.isAnonymous) {
            applyPayloadsLocally(profiles)
            return
        }
        if (CloudflareAccountClient.enabled) {
            val current = _state.value.profiles.associateBy { it.profileIndex }
            val accountId = (AuthRepository.state.value as? AuthState.Authenticated)?.userId.orEmpty()
            profiles.forEach { requested ->
                val old = current[requested.profileIndex]
                if (old != null && old.id.isNotBlank() && accountId.isNotBlank()) {
                    if (old.avatarUrl != requested.avatarUrl) CloudflareProfileMediaSync.edited(accountId, old.id, "avatar", requested.avatarUrl)
                    if (old.profileBackgroundUrl != requested.profileBackgroundUrl) CloudflareProfileMediaSync.edited(accountId, old.id, "background", requested.profileBackgroundUrl)
                }
            }
            // Keep the desired local pictures even if profile metadata is temporarily offline.
            applyPayloadsLocally(profiles, preserveCloudIds = true)
            // Preserve the cloud UUID of every existing profile; never send a
            // Better Auth user to the retired profile RPC.
            try {
                val account = AuthRepository.state.value as? AuthState.Authenticated
                    ?: error("Compte Kovelyx non connecté")
                val remote = CloudflareAccountClient.accountProfiles()["profiles"]
                    ?.jsonArray.orEmpty().map { it.jsonObject }
                check((AuthRepository.state.value as? AuthState.Authenticated)?.userId == account.userId) { "Compte modifié" }
                val existingByIndex = _state.value.profiles.associateBy { it.profileIndex }
                val reservedUuids = existingByIndex.values.mapNotNull { it.id.takeIf(String::isNotBlank) }.toMutableSet()
                val merged = profiles.sortedBy { it.profileIndex }.map { requested ->
                    val knownId = existingByIndex[requested.profileIndex]?.id.orEmpty()
                    val knownRemote = remote.firstOrNull {
                        it["id"]?.jsonPrimitive?.content == knownId && knownId.isNotBlank()
                    }
                    check(knownId.isBlank() || knownRemote != null) { "Profil Cloudflare lié inaccessible" }
                    val candidates = if (knownId.isBlank() && current[requested.profileIndex] != null) remote.filter {
                        val id = it["id"]?.jsonPrimitive?.content.orEmpty()
                        id.isNotBlank() && id !in reservedUuids &&
                            it["displayName"]?.jsonPrimitive?.content?.equals(requested.name, ignoreCase = true) == true
                    } else emptyList()
                    val match = knownRemote ?: candidates.singleOrNull()?.takeIf {
                        profiles.count { p -> p.name.equals(requested.name, ignoreCase = true) } == 1
                    }
                    val uuid = match?.get("id")?.jsonPrimitive?.content
                        ?: CloudflareAccountClient.createProfile(requested.name)
                    reservedUuids += uuid
                    check((AuthRepository.state.value as? AuthState.Authenticated)?.userId == account.userId) { "Compte modifié" }
                    val oldName = match?.get("displayName")?.jsonPrimitive?.content
                    if (oldName != null && oldName != requested.name) {
                        CloudflareAccountClient.renameProfile(uuid, requested.name)
                    }
                    val old = existingByIndex[requested.profileIndex]
                    if (old?.avatarUrl != requested.avatarUrl) CloudflareProfileMediaSync.edited(account.userId, uuid, "avatar", requested.avatarUrl)
                    if (old?.profileBackgroundUrl != requested.profileBackgroundUrl) CloudflareProfileMediaSync.edited(account.userId, uuid, "background", requested.profileBackgroundUrl)
                    NuvioProfile(
                        id = uuid, userId = account.userId,
                        profileIndex = requested.profileIndex, name = requested.name,
                        avatarColorHex = requested.avatarColorHex,
                        avatarId = requested.avatarId, avatarUrl = requested.avatarUrl,
                        profileBackgroundId = requested.profileBackgroundId,
                        profileBackgroundUrl = requested.profileBackgroundUrl,
                        usesPrimaryAddons = requested.usesPrimaryAddons,
                        usesPrimaryPlugins = requested.usesPrimaryPlugins,
                        pinEnabled = old?.pinEnabled ?: false,
                    )
                }
                check((AuthRepository.state.value as? AuthState.Authenticated)?.userId == account.userId) { "Compte modifié" }
                _state.value = _state.value.copy(
                    profiles = merged, isLoaded = true,
                    activeProfile = merged.firstOrNull { it.profileIndex == activeProfileIndex }
                        ?: merged.firstOrNull()
                )
                syncPinCache(merged)
                persist()
                syncCloudflareProfileImages(reportFailure = true)
            } catch (error: Throwable) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                log.e(error) { "Échec de la mise à jour des profils Kovelyx Cloudflare" }
            } finally {
                // The durable image outbox also retries after leaving the edit screen.
                com.kovelyx.app.core.cloud.CloudflareDataSync.request(activeProfileIndex)
            }
            return
        }

        // Do not send private file URIs or machine-specific paths to Legacy.
        val syncPayloads = profiles.map { item ->
            item.copy(
                avatarUrl = item.avatarUrl?.takeUnless(ProfileLocalImages::isManagedUri),
                profileBackgroundUrl = item.profileBackgroundUrl?.takeUnless(ProfileLocalImages::isManagedUri),
            )
        }
        applyPayloadsLocally(profiles)
    }

    suspend fun createProfile(
        name: String,
        avatarColorHex: String,
        avatarId: String? = null,
        avatarUrl: String? = null,
        profileBackgroundId: String? = null,
        profileBackgroundUrl: String? = null,
        usesPrimaryAddons: Boolean = false,
    ) {
        val existing = _state.value.profiles
        val nextIndex = ((1..MAX_PROFILES).toSet() - existing.map { it.profileIndex }.toSet()).minOrNull() ?: return
        resetUnusedWatchSlot(nextIndex)

        val allPayloads = existing.map { profile ->
            ProfilePushPayload(
                profileIndex = profile.profileIndex,
                name = profile.name,
                avatarColorHex = profile.avatarColorHex,
                usesPrimaryAddons = profile.usesPrimaryAddons,
                usesPrimaryPlugins = profile.usesPrimaryPlugins,
                avatarId = profile.avatarId,
                avatarUrl = profile.avatarUrl,
                profileBackgroundId = profile.profileBackgroundId,
                profileBackgroundUrl = profile.profileBackgroundUrl,
            )
        } + ProfilePushPayload(
            profileIndex = nextIndex,
            name = name,
            avatarColorHex = avatarColorHex,
            usesPrimaryAddons = usesPrimaryAddons,
            avatarId = avatarId,
            avatarUrl = avatarUrl,
            profileBackgroundId = profileBackgroundId,
            profileBackgroundUrl = profileBackgroundUrl,
        )

        pushProfiles(allPayloads)
    }

    suspend fun updateProfile(
        profileIndex: Int,
        name: String,
        avatarColorHex: String,
        avatarId: String? = null,
        avatarUrl: String? = null,
        profileBackgroundId: String? = null,
        profileBackgroundUrl: String? = null,
        usesPrimaryAddons: Boolean = false,
    ) {
        val allPayloads = _state.value.profiles.map { profile ->
            if (profile.profileIndex == profileIndex) {
                ProfilePushPayload(
                    profileIndex = profileIndex,
                    name = name,
                    avatarColorHex = avatarColorHex,
                    usesPrimaryAddons = usesPrimaryAddons,
                    avatarId = avatarId,
                    avatarUrl = avatarUrl,
                    profileBackgroundId = profileBackgroundId,
                    profileBackgroundUrl = profileBackgroundUrl,
                )
            } else {
                ProfilePushPayload(
                    profileIndex = profile.profileIndex,
                    name = profile.name,
                    avatarColorHex = profile.avatarColorHex,
                    usesPrimaryAddons = profile.usesPrimaryAddons,
                    usesPrimaryPlugins = profile.usesPrimaryPlugins,
                    avatarId = profile.avatarId,
                    avatarUrl = profile.avatarUrl,
                    profileBackgroundId = profile.profileBackgroundId,
                    profileBackgroundUrl = profile.profileBackgroundUrl,
                )
            }
        }

        pushProfiles(allPayloads)
    }

    suspend fun deleteProfile(profileIndex: Int) {
        // Remove the local overrides for the deleted profile without affecting other accounts.
        val owner = (AuthRepository.state.value as? AuthState.Authenticated)?.userId.orEmpty()
        if (CloudflareAccountClient.enabled) {
            // Delete only the specifically selected remote UUID; preserve all
            // remaining local profiles and never invoke the old Legacy RPC.
            try {
                val selected = _state.value.profiles.firstOrNull {
                    it.profileIndex == profileIndex
                } ?: return
                if (selected.id.isBlank()) {
                    throw IllegalStateException("Profil Cloudflare sans identifiant distant")
                }
                CloudflareAccountClient.deleteProfile(selected.id)
                clearRetiredStartupProfile(profileIndex)
                val remaining = _state.value.profiles.filterNot {
                    it.profileIndex == profileIndex
                }
                ProfilePinCacheStorage.removePayload(profileIndex)
                if (owner.isNotBlank()) {
                    ProfileLocalImages.saveImage(owner, profileIndex, false, null)
                    ProfileLocalImages.saveImage(owner, profileIndex, true, null)
                }
                ServerRepository.removeProfile(profileIndex)
                val active = remaining.firstOrNull {
                    it.profileIndex == activeProfileIndex
                } ?: remaining.firstOrNull()
                if (active != null) activeProfileIndex = active.profileIndex
                _state.value = _state.value.copy(profiles = remaining, activeProfile = active)
                persist()
            } catch (error: Throwable) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                log.e(error) { "Impossible de supprimer le profil Kovelyx Cloudflare" }
            }
            return
        }

        if (owner.isNotBlank()) {
            ProfileLocalImages.saveImage(owner, profileIndex, false, null)
            ProfileLocalImages.saveImage(owner, profileIndex, true, null)
        }
        if (AuthRepository.state.value.isAnonymous) {
            clearRetiredStartupProfile(profileIndex)
            val remaining = _state.value.profiles.filter { it.profileIndex != profileIndex }
            ProfilePinCacheStorage.removePayload(profileIndex)
            ServerRepository.removeProfile(profileIndex)
            _state.value = _state.value.copy(
                profiles = remaining,
                activeProfile = if (_state.value.activeProfile?.profileIndex == profileIndex) remaining.firstOrNull() else _state.value.activeProfile,
            )
            if (_state.value.activeProfile != null) {
                activeProfileIndex = _state.value.activeProfile!!.profileIndex
            }
            persist()
            return
        }
        clearRetiredStartupProfile(profileIndex)
        val remaining = _state.value.profiles.filterNot { it.profileIndex == profileIndex }
        ProfilePinCacheStorage.removePayload(profileIndex)
        ServerRepository.removeProfile(profileIndex)
        val selected = remaining.firstOrNull { it.profileIndex == activeProfileIndex }
            ?: remaining.firstOrNull()
        if (selected != null) activeProfileIndex = selected.profileIndex
        _state.value = _state.value.copy(profiles = remaining, activeProfile = selected)
        persist()
    }

    private fun updateCloudPinFlag(profileIndex: Int, enabled: Boolean) {
        val updated = _state.value.profiles.map { profile ->
            if (profile.profileIndex == profileIndex) profile.copy(pinEnabled = enabled) else profile
        }
        _state.value = _state.value.copy(
            profiles = updated,
            activeProfile = updated.firstOrNull { it.profileIndex == activeProfileIndex }
        )
        persist()
    }

    /**
     * /v1/profiles contains explicit true AND false PIN flags. The older PIN
     * listing contains only locked rows, so absence is not a trusted identity.
     * A failed request never overwrites cached lock flags. When the server cannot
     * answer, the last flags it confirmed keep protecting the profiles.
     */
    suspend fun refreshProfileEntryPinStates(): Map<String, Boolean>? {
        val account = AuthRepository.state.value as? AuthState.Authenticated ?: return null
        if (account.isAnonymous || !CloudflareAccountClient.enabled) return emptyMap()
        val session = CloudflareAccountClient.currentSession ?: return null
        if (!CloudflareAccountClient.sessionVerified.value) return savedProfilePinStates(_state.value.profiles, account.userId)
        return try {
            val rows = CloudflareAccountClient.accountProfiles()["profiles"]?.jsonArray ?: return null
            val flags = rows.mapNotNull { element ->
                val row = element.jsonObject
                val id = row["id"]?.jsonPrimitive?.content ?: return@mapNotNull null
                val enabled = row["pinEnabled"]?.jsonPrimitive?.content?.toBooleanStrictOrNull()
                    ?: return@mapNotNull null
                id to enabled
            }.groupBy { it.first }.mapNotNull { (id, entries) ->
                entries.singleOrNull()?.let { id to it.second }
            }.toMap()
            if (AuthRepository.state.value != account ||
                CloudflareAccountClient.currentSession?.bearerToken != session.bearerToken) return null
            val current = _state.value
            val updated = current.profiles.map { profile ->
                flags[profile.id]?.let { profile.copy(pinEnabled = it) } ?: profile
            }
            if (updated != current.profiles) {
                _state.value = current.copy(
                    profiles = updated,
                    activeProfile = updated.firstOrNull { it.profileIndex == activeProfileIndex },
                )
                persist()
            }
            flags
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: CloudUnavailableException) {
            if (AuthRepository.state.value == account) savedProfilePinStates(_state.value.profiles, account.userId) else null
        } catch (_: Exception) {
            null
        }
    }

    /** Check the intended identity, not merely a reused profile slot. */
    suspend fun entryPinRequired(profile: NuvioProfile): Boolean? {
        val account = AuthRepository.state.value as? AuthState.Authenticated ?: return null
        if (_state.value.profiles.none {
                it.profileIndex == profile.profileIndex && it.id == profile.id && it.userId == profile.userId
            }) return null
        if (account.isAnonymous || !CloudflareAccountClient.enabled) return profile.pinEnabled
        if (profile.id.isBlank()) return null
        val flags = refreshProfileEntryPinStates() ?: return null
        if (AuthRepository.state.value != account || _state.value.profiles.none {
                it.profileIndex == profile.profileIndex && it.id == profile.id && it.userId == profile.userId
            }) return null
        return flags[profile.id]
    }

    internal fun currentProfileIdentity(profile: NuvioProfile): NuvioProfile? =
        _state.value.profiles.singleOrNull {
            it.profileIndex == profile.profileIndex && it.id == profile.id && it.userId == profile.userId
        }

    suspend fun verifyPin(profile: NuvioProfile, pin: String): PinVerifyResult {
        val account = AuthRepository.state.value
        if (currentProfileIdentity(profile) == null) return PinVerifyResult(unlocked = false)
        val result = verifyPin(profile.profileIndex, pin)
        return if (AuthRepository.state.value == account && currentProfileIdentity(profile) != null) result
        else PinVerifyResult(unlocked = false)
    }

    suspend fun verifyPin(profileIndex: Int, pin: String): PinVerifyResult {
        if (CloudflareAccountClient.enabled) {
            val uuid = _state.value.profiles.firstOrNull { it.profileIndex == profileIndex }?.id.orEmpty()
            if (CloudflareAccountClient.currentSession == null || uuid.length != 36 ||
                !CloudflareAccountClient.sessionVerified.value)
                return verifyPinLocally(profileIndex, pin)
            return runCatching {
                val response = CloudflareAccountClient.verifyCloudProfilePin(uuid, pin)
                val unlocked = response["unlocked"]?.jsonPrimitive?.content == "true"
                val retry = response["retryAfterSeconds"]?.jsonPrimitive?.content?.toIntOrNull() ?: 0
                if (unlocked) rememberVerifiedPin(profileIndex = profileIndex, pin = pin)
                PinVerifyResult(unlocked = unlocked, retryAfterSeconds = retry)
            }.getOrElse { error ->
                if (error is kotlinx.coroutines.CancellationException) throw error
                log.w(error) { "Vérification PIN Cloudflare indisponible" }
                if (error is CloudUnavailableException) return verifyPinLocally(profileIndex, pin)
                PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_offline_verification_requires_online))
            }
        }
        return verifyPinLocally(profileIndex, pin)
    }

    suspend fun setPin(profileIndex: Int, pin: String, currentPin: String? = null): PinVerifyResult {
        if (CloudflareAccountClient.enabled) {
            val uuid = _state.value.profiles.firstOrNull { it.profileIndex == profileIndex }?.id.orEmpty()
            if (uuid.length != 36 || CloudflareAccountClient.currentSession == null)
                return PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_set_requires_internet))
            return runCatching {
                CloudflareAccountClient.setCloudProfilePin(uuid, pin, currentPin)
                rememberVerifiedPin(profileIndex = profileIndex, pin = pin)
                updateCloudPinFlag(profileIndex, true)
                PinVerifyResult(unlocked = true)
            }.getOrElse { error ->
                log.e(error) { "Création PIN Cloudflare refusée" }
                PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_set_failed))
            }
        }
        return PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_set_requires_internet))
    }

    suspend fun clearPin(profileIndex: Int, currentPin: String? = null): PinVerifyResult {
        if (CloudflareAccountClient.enabled) {
            val uuid = _state.value.profiles.firstOrNull { it.profileIndex == profileIndex }?.id.orEmpty()
            if (uuid.length != 36 || CloudflareAccountClient.currentSession == null)
                return PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_clear_requires_internet))
            return runCatching {
                CloudflareAccountClient.clearCloudProfilePin(uuid, currentPin)
                ProfilePinCacheStorage.removePayload(profileIndex)
                updateCloudPinFlag(profileIndex, false)
                PinVerifyResult(unlocked = true)
            }.getOrElse { error ->
                log.e(error) { "Suppression PIN Cloudflare refusée" }
                PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_clear_failed))
            }
        }
        return PinVerifyResult(unlocked = false, message = getString(Res.string.profile_pin_clear_requires_internet))
    }

    suspend fun clearPinWithPassword(profileIndex: Int, accountPassword: String) {
        throw UnsupportedOperationException("Réinitialisation du code PIN par mot de passe non disponible sur Cloudflare")
    }

    suspend fun pullProfileLocks(): List<ProfileLockState> {
        if (CloudflareAccountClient.enabled) {
            return runCatching {
                val status = CloudflareAccountClient.cloudProfilePins()
                val enabled = status["profiles"]?.jsonArray.orEmpty()
                    .mapNotNull { it.jsonObject["profileId"]?.jsonPrimitive?.content }.toSet()
                _state.value.profiles.map { profile ->
                    ProfileLockState(profileIndex = profile.profileIndex, pinEnabled = profile.id in enabled)
                }.also { states ->
                    states.forEach { updateCloudPinFlag(it.profileIndex, it.pinEnabled) }
                }
            }.getOrElse { error ->
                log.w(error) { "État PIN Cloudflare indisponible, cache local conservé" }
                _state.value.profiles.map {
                    ProfileLockState(profileIndex = it.profileIndex, pinEnabled = it.pinEnabled)
                }
            }
        }
        return _state.value.profiles.map {
            ProfileLockState(profileIndex = it.profileIndex, pinEnabled = it.pinEnabled)
        }
    }

    private fun applyPayloadsLocally(payloads: List<ProfilePushPayload>, preserveCloudIds: Boolean = false) {
        val authState = AuthRepository.state.value as? AuthState.Authenticated ?: return
        val profiles = payloads.map { p ->
            NuvioProfile(
                id = if (preserveCloudIds) _state.value.profiles.firstOrNull { it.profileIndex == p.profileIndex }?.id.orEmpty() else "",
                userId = authState.userId,
                profileIndex = p.profileIndex,
                name = p.name,
                avatarColorHex = p.avatarColorHex,
                avatarId = p.avatarId,
                avatarUrl = p.avatarUrl,
                profileBackgroundId = p.profileBackgroundId,
                profileBackgroundUrl = p.profileBackgroundUrl,
                usesPrimaryAddons = p.usesPrimaryAddons,
                usesPrimaryPlugins = p.usesPrimaryPlugins,
                pinEnabled = _state.value.profiles.firstOrNull { it.profileIndex == p.profileIndex }?.pinEnabled ?: false,
            )
        }.sortedBy { it.profileIndex }
        _state.value = _state.value.copy(
            profiles = profiles,
            isLoaded = true,
            activeProfile = profiles.find { it.profileIndex == activeProfileIndex } ?: profiles.firstOrNull(),
        )
        if (_state.value.activeProfile != null) {
            activeProfileIndex = _state.value.activeProfile!!.profileIndex
        }
        syncPinCache(profiles)
        persist()
    }

    private fun decodeStoredPayload(): StoredProfilePayload? {
        val payload = ProfileStorage.loadPayload().orEmpty().trim()
        if (payload.isEmpty()) return null

        return runCatching {
            json.decodeFromString<StoredProfilePayload>(payload)
        }.getOrNull()
    }

    private fun applyStoredPayload(stored: StoredProfilePayload) {
        val profiles = stored.profiles.sortedBy { it.profileIndex }
        activeProfileIndex = stored.activeProfileIndex
        _state.value = ProfileState(
            profiles = profiles,
            activeProfile = profiles.find { it.profileIndex == activeProfileIndex } ?: profiles.firstOrNull(),
            isLoaded = profiles.isNotEmpty(),
            hasEverSelectedProfile = stored.hasEverSelectedProfile,
            rememberLastProfileEnabled = stored.rememberLastProfileEnabled,
            fixedStartupProfileKey = stored.fixedStartupProfileKey,
        )
        _state.value.activeProfile?.let { activeProfileIndex = it.profileIndex }
        syncPinCache(profiles)
    }

    private fun rememberVerifiedPin(profileIndex: Int, pin: String) {
        val profile = _state.value.profiles.find { it.profileIndex == profileIndex }
        val salt = generateProfilePinSalt()
        val payload = CachedProfilePinPayload(
            salt = salt,
            digest = hashProfilePin(profileIndex = profileIndex, salt = salt, pin = pin),
            profileUpdatedAt = profile?.updatedAt.orEmpty(),
            profileId = profile?.id.orEmpty(),
        )
        ProfilePinCacheStorage.savePayload(profileIndex, json.encodeToString(payload))
    }

    private fun verifyPinLocally(profileIndex: Int, pin: String): PinVerifyResult {
        val profile = _state.value.profiles.find { it.profileIndex == profileIndex }
        if (profile?.pinEnabled != true) {
            return PinVerifyResult(unlocked = false)
        }

        val payload = ProfilePinCacheStorage.loadPayload(profileIndex).orEmpty().trim()
        if (payload.isEmpty()) {
            return PinVerifyResult(
                unlocked = false,
                message = localizedString(Res.string.profile_pin_offline_verification_requires_online),
            )
        }

        val cached = runCatching {
            json.decodeFromString<CachedProfilePinPayload>(payload)
        }.getOrNull() ?: return PinVerifyResult(
            unlocked = false,
            message = localizedString(Res.string.profile_pin_offline_verification_requires_online),
        )

        if (
            cached.profileUpdatedAt.isNotBlank() &&
            profile.updatedAt.isNotBlank() &&
            cached.profileUpdatedAt != profile.updatedAt
        ) {
            ProfilePinCacheStorage.removePayload(profileIndex)
            return PinVerifyResult(
                unlocked = false,
                message = localizedString(Res.string.profile_pin_changed_requires_refresh),
            )
        }

        // Slots are reused between accounts: a code only opens the profile it was verified for.
        if (cached.profileId != profile.id) {
            return PinVerifyResult(
                unlocked = false,
                message = localizedString(Res.string.profile_pin_offline_verification_requires_online),
            )
        }

        val now = kotlin.time.Clock.System.now().toEpochMilliseconds()
        val waitSeconds = cached.retryAfterSeconds(now)
        if (waitSeconds > 0) return PinVerifyResult(unlocked = false, retryAfterSeconds = waitSeconds)

        val digest = hashProfilePin(profileIndex = profileIndex, salt = cached.salt, pin = pin)
        val updated = if (digest == cached.digest) cached.afterSuccess() else cached.afterFailure(now)
        if (updated != cached) ProfilePinCacheStorage.savePayload(profileIndex, json.encodeToString(updated))
        return if (digest == cached.digest) {
            PinVerifyResult(unlocked = true)
        } else {
            PinVerifyResult(
                unlocked = false,
                retryAfterSeconds = updated.retryAfterSeconds(now),
                message = localizedString(Res.string.pin_incorrect),
            )
        }
    }

    private fun syncPinCache(profiles: List<NuvioProfile>) {
        val profilesByIndex = profiles.associateBy { it.profileIndex }
        for (profileIndex in 1..MAX_PROFILES) {
            val profile = profilesByIndex[profileIndex]
            if (profile == null || !profile.pinEnabled) {
                ProfilePinCacheStorage.removePayload(profileIndex)
                continue
            }

            val raw = ProfilePinCacheStorage.loadPayload(profileIndex).orEmpty().trim()
            if (raw.isEmpty()) continue

            val cached = runCatching {
                json.decodeFromString<CachedProfilePinPayload>(raw)
            }.getOrNull() ?: run {
                ProfilePinCacheStorage.removePayload(profileIndex)
                continue
            }

            if (
                cached.profileUpdatedAt.isNotBlank() &&
                profile.updatedAt.isNotBlank() &&
                cached.profileUpdatedAt != profile.updatedAt
            ) {
                ProfilePinCacheStorage.removePayload(profileIndex)
            }
        }
    }

    private fun persist() {
        val authState = AuthRepository.state.value as? AuthState.Authenticated ?: return
        val state = _state.value
        ProfileStorage.savePayload(
            json.encodeToString(
                StoredProfilePayload(
                    userId = authState.userId,
                    activeProfileIndex = activeProfileIndex,
                    hasEverSelectedProfile = state.hasEverSelectedProfile,
                    rememberLastProfileEnabled = state.rememberLastProfileEnabled,
                    fixedStartupProfileKey = state.fixedStartupProfileKey,
                    profiles = state.profiles,
                ),
            ),
        )
    }
}

@kotlinx.serialization.Serializable
data class ProfileLockState(
    @kotlinx.serialization.SerialName("profile_index") val profileIndex: Int,
    @kotlinx.serialization.SerialName("pin_enabled") val pinEnabled: Boolean = false,
    @kotlinx.serialization.SerialName("pin_locked_until") val pinLockedUntil: String? = null,
)
