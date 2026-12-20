package com.kovelyx.tv.core.sync

import kotlinx.coroutines.flow.drop
import com.kovelyx.tv.core.recommendations.TvRecommendationManager
import com.kovelyx.maintenance.ui.PlaybackSyncCadence
import android.util.Log
import com.kovelyx.tv.core.auth.CloudflareTvAccountClient
import com.kovelyx.tv.core.profile.ProfileManager
import com.kovelyx.tv.data.local.LibraryPreferences
import com.kovelyx.tv.data.local.WatchProgressPreferences
import com.kovelyx.tv.data.local.WatchedItemsPreferences
import com.kovelyx.tv.domain.model.LibraryDeltaEvent
import com.kovelyx.tv.domain.model.PosterShape
import com.kovelyx.tv.domain.model.SavedLibraryItem
import com.kovelyx.tv.domain.model.WatchProgress
import com.kovelyx.tv.domain.model.WatchedItem
import com.kovelyx.tv.domain.model.librarySyncIdentity
import java.util.concurrent.ConcurrentHashMap
import javax.inject.Inject
import javax.inject.Singleton
import com.kovelyx.maintenance.ui.DeviceSync
import com.kovelyx.maintenance.ui.RecentDeletes
import com.kovelyx.maintenance.ui.Recovery
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject

/**
 * Android TV Cloudflare synchronization. Shares the mobile/desktop JSON contract
 * and never makes a Legacy RPC. Only active, authenticated profiles are synced.
 * Pending library writes are pushed before remote reconciliation.
 */
@Singleton
class CloudflareTvDataSync @Inject constructor(
    private val profileManager: ProfileManager,
    private val library: LibraryPreferences,
    private val progress: WatchProgressPreferences,
    private val watched: WatchedItemsPreferences,
    private val mutations: WatchStateMutationStore,
    private val addons: AddonSyncService,
    private val catalogues: CloudflareTvCatalogueSync,
    private val preferences: CloudflareTvPreferencesSync,
    private val profileMedia: CloudflareTvProfileMediaSync
) {
    private val health get() = com.kovelyx.maintenance.ui.SyncHealth
    private val recent = RecentDeletes()
    private fun activeScope(): String? {
        val owner = CloudflareTvAccountClient.account?.id ?: return null
        val profile = profileManager.activeProfileId.value
        val uuid = profileManager.profiles.value.singleOrNull { it.id == profile }?.cloudProfileId ?: return null
        return "$owner:$uuid"
    }

    fun recovery(): Recovery? {
        val scope = activeScope() ?: return null
        val entry = recent.latest(scope) ?: return null
        val profile = profileManager.activeProfileId.value
        return Recovery(entry.category) {
            mutex.withLock {
                recent.recover(activeScope().orEmpty(), entry) {
                    CloudflareTvAccountClient.writeSync(scope.substringAfterLast(':'), it.category, it.key,
                        JSONObject(it.payload), it.revision)
                    request(profile)
                }
            }
        }
    }

    private fun healthKey(owner: String, profileId: Int) = "$owner:$profileId"
    suspend fun diagnosticText(): String {
        val account = CloudflareTvAccountClient.account ?: return "Mode local : aucun compte connecté"
        val profile = profileManager.activeProfileId.value
        val state = library.getSyncState(profile)
        val pending = state.pendingUpsertKeys.size + state.pendingDeleteKeys.size
        val watchPending = mutations.pendingProgressUpserts(profile).size + mutations.pendingProgressDeletes(profile).size +
            mutations.pendingWatchedUpserts(profile).size + mutations.pendingWatchedDeletes(profile).size
        return health.describe(healthKey(account.id, profile)) + "\nBibliothèque : $pending modification(s) en attente\nProgression et vu : $watchPending modification(s) en attente" +
            DeviceSync.describe(activeScope()) +
            if (CloudflareTvCatalogueAccess.pinnedTmdbKey().isNotBlank()) "\nTMDB : clé verrouillée sur ce profil" else ""
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val mutex = Mutex()
    private val inFlight = ConcurrentHashMap.newKeySet<Int>()
    // A local edit made during a network sync must be retried once the current
    // snapshot finishes, not silently discarded by the inFlight gate.
    private val rerunRequested = ConcurrentHashMap.newKeySet<Int>()

    private val cadence = PlaybackSyncCadence()

    fun requestDuringPlayback(profileId: Int) {
        val owner = CloudflareTvAccountClient.account?.id ?: return
        if (cadence.admit(owner, profileId, TvRecommendationManager.isPlaybackActive.value)) request(profileId)
    }

    init {
        scope.launch {
            TvRecommendationManager.isPlaybackActive.drop(1).collect { playing ->
                if (!playing && CloudflareTvAccountClient.account != null) request(profileManager.activeProfileId.value)
            }
        }
        // Observe actual local TV changes (player position, library, watched flags).
        // Only different snapshots trigger an upload; echo updates don't loop.
        scope.launch {
            profileManager.activeProfileId.collectLatest { profileId ->
                var previous: Pair<List<SavedLibraryItem>, List<WatchedItem>>? = null
                combine(
                    library.libraryItems,
                    progress.observeAllRawProgress(profileId),
                    watched.observeAllItems(profileId)
                ) { libraryItems, positions, history ->
                    Triple(libraryItems, positions, history)
                }.cloudflareSnapshotUpdates()
                    .collect { (items, _, history) ->
                        val collections = items to history
                        if (CloudflareTvAccountClient.account != null) {
                            if (previous == collections) requestDuringPlayback(profileId) else request(profileId)
                        }
                        previous = collections
                    }
            }
        }
    }

    fun request(profileId: Int) {
        if (!CloudflareTvAccountClient.enabled) return
        CloudflareTvAccountClient.account?.let { health.queued(healthKey(it.id, profileId)) }
        if (!inFlight.add(profileId)) {
            rerunRequested.add(profileId)
            return
        }
        scope.launch {
            try {
                var retryDelayMs = 2_000L
                do {
                    // Local edits are already persisted. Coalesce repeated requests, including playback ticks.
                    delay(10_000L)
                    rerunRequested.remove(profileId)
                    try {
                        synchronize(profileId)
                        retryDelayMs = 2_000L
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (error: Exception) {
                        Log.w(TAG, "Synchronisation D1 TV différée : reprise automatique, données locales préservées", error)
                        if (CloudflareTvAccountClient.account == null ||
                            profileManager.activeProfileId.value != profileId) break
                        val quota = error.message.orEmpty().contains("HTTP 429") ||
                            error.message.orEmpty().contains("quota", ignoreCase = true)
                        if (quota) retryDelayMs = maxOf(retryDelayMs, 15 * 60_000L)
                        delay(retryDelayMs)
                        retryDelayMs = (retryDelayMs * 2).coerceAtMost(if (quota || retryDelayMs >= 15 * 60_000L) 60 * 60_000L else 60_000L)
                        rerunRequested.add(profileId)
                    }
                    // Les modifications reçues pendant la requête sont reprises.
                } while (rerunRequested.remove(profileId))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } finally {
                inFlight.remove(profileId)
                // Close the race between the last loop condition and removing
                // the in-flight marker. A pending edit always gets a new run.
                if (rerunRequested.remove(profileId)) request(profileId)
            }
        }
    }

    suspend fun synchronize(profileId: Int) = mutex.withLock {
        val owner = CloudflareTvAccountClient.account?.id ?: return@withLock
        if (profileManager.activeProfileId.value != profileId) return@withLock
        val diagnosticKey = healthKey(owner, profileId)
        val generation = health.started(diagnosticKey)
        try {
        var imagesReady = true
        try { profileMedia.synchronize(reportFailure = true, includeImages = false) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) { imagesReady = false; Log.w(TAG, "Profils Cloudflare différés", error) }
        // Never equate the numeric local ID with an ordinal in the cloud list:
        // deleted/reordered profiles would silently mix another person's history.
        val localProfile = profileManager.profiles.value
            .firstOrNull { it.id == profileId } ?: return@withLock
        val remoteProfiles = CloudflareTvAccountClient.cloudProfiles()
        val linkedUuid = localProfile.cloudProfileId
        val otherLinkedUuids = profileManager.profiles.value.filter { it.id != profileId }.mapNotNull { it.cloudProfileId }.toSet()
        if (linkedUuid != null && linkedUuid in otherLinkedUuids) {
            Log.w(TAG, "Identifiant cloud partagé entre profils : synchronisation bloquée")
            return@withLock
        }
        val matchingProfiles = remoteProfiles.filter {
            it.first !in otherLinkedUuids && it.second.equals(localProfile.name, ignoreCase = true)
        }
        val uuid = when {
            linkedUuid != null && remoteProfiles.any { it.first == linkedUuid } -> linkedUuid
            linkedUuid != null -> {
                // An old linked UUID is not part of this account. Never silently
                // switch the local history into another profile or another owner.
                Log.w(TAG, "Profil Cloudflare lié inaccessible ; aucune fusion automatique")
                return@withLock
            }
            matchingProfiles.size == 1 -> matchingProfiles.single().first
            remoteProfiles.size == 1 && profileId == 1 && remoteProfiles.single().first !in otherLinkedUuids -> remoteProfiles.single().first
            remoteProfiles.isEmpty() && profileId == 1 -> {
                // A TV-first account has no D1 profiles yet. Previously every
                // sync was silently skipped forever until another device
                // created a profile. Create the default only on empty accounts.
                CloudflareTvAccountClient.createCloudProfile(localProfile.name)
            }
            matchingProfiles.isEmpty() && remoteProfiles.size < 8 &&
                profileManager.profiles.value.count { it.name.equals(localProfile.name, true) } == 1 -> {
                CloudflareTvAccountClient.createCloudProfile(localProfile.name)
            }
            else -> {
                Log.w(TAG, "Profil TV ambigu : synchronisation Cloudflare non effectuée")
                return@withLock
            }
        }
        if (localProfile.cloudProfileId != uuid) {
            if (!profileManager.linkCloudProfile(profileId, uuid)) return@withLock
        }
        val rows = CloudflareTvAccountClient.syncRows(uuid)
        if (CloudflareTvAccountClient.account?.id != owner ||
            profileManager.activeProfileId.value != profileId ||
            profileManager.profiles.value.singleOrNull { it.cloudProfileId == uuid }?.id != profileId) return@withLock
        var catalogueAccessReady = true
        try { CloudflareTvCatalogueAccess.synchronize(profileManager, profileId, uuid, rows) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { catalogueAccessReady = false; Log.w(TAG, "Accès catalogues privé en attente") }
        if (CloudflareTvAccountClient.account?.id != owner ||
            profileManager.activeProfileId.value != profileId) return@withLock
        // Reconcile addons before any history or library upload can block the pull.
        var addonsReady = true
        try { addons.synchronizeCloudAddons(uuid, rows, expectedActiveId = profileId, expectedOwner = owner) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) { addonsReady = false; Log.w(TAG, "Extensions Cloudflare différées, configuration locale conservée", error) }
        fun requireSameProfile() {
            check(CloudflareTvAccountClient.account?.id == owner && profileManager.activeProfileId.value == profileId &&
                profileManager.profiles.value.singleOrNull { it.cloudProfileId == uuid }?.id == profileId) {
                "Compte ou profil modifié pendant la synchronisation"
            }
        }
        requireSameProfile()
        val remote = rows.associateBy {
            it.optString("category") + "|" + it.optString("itemKey")
        }
        val deletedKeys = flushCloudflareWatchDeletes(
            profileId, mutations,
            remote.filterKeys { it.startsWith("watch_progress|") }.mapKeys {
                it.key.removePrefix("watch_progress|")
            }.mapValues { (key, row) -> CloudflareDeleteRow(key, revision(row), deleted(row),
                activityAt = payload(row)?.optLong("lastUpdatedEpochMs") ?: 0L) },
            remote.filterKeys { it.startsWith("watched_items|") }.map { (key, row) ->
                val data = payload(row)
                CloudflareDeleteRow(key.removePrefix("watched_items|"), revision(row), deleted(row),
                    data?.optString("id").orEmpty(),
                    data?.takeIf { it.has("season") }?.optInt("season"),
                    data?.takeIf { it.has("episode") }?.optInt("episode"),
                    activityAt = data?.optLong("markedAtEpochMs") ?: 0L)
            }
        ) { category, key, revision ->
            requireSameProfile()
            CloudflareTvAccountClient.writeSync(uuid, category, key,
                JSONObject().put("removed", true), revision, deleted = true)
            recent.record("$owner:$uuid", category, key, payload(remote["$category|$key"])?.toString(), revision)
        }
        requireSameProfile()
        syncLibrary(profileId, uuid, remote)
        requireSameProfile()
        syncProgress(profileId, uuid, remote.filterKeys {
            !it.startsWith("watch_progress|") || it.removePrefix("watch_progress|") !in deletedKeys.progress
        }, deletedKeys.progress)
        requireSameProfile()
        syncWatched(profileId, uuid, remote.filterKeys {
            !it.startsWith("watched_items|") || it.removePrefix("watched_items|") !in deletedKeys.watched
        }, deletedKeys.watched)
        // Addons are already reconciled; apply their layout after watch state.
        requireSameProfile()
        val catalogueReady = try { catalogues.synchronize(profileId, uuid, rows) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { false }
        requireSameProfile()
        var preferencesReady = true
        try { preferencesReady = preferences.synchronize(profileId, uuid, rows) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) { preferencesReady = false; Log.w(TAG, "Préférences TV différées", error) }
        requireSameProfile()
        try { profileMedia.synchronize(reportFailure = true) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) { imagesReady = false; Log.w(TAG, "Images Cloudflare différées", error) }
        requireSameProfile()
        check(preferencesReady) { "Préférences TV en attente" }
        check(addonsReady) { "Extensions TV en attente" }
        check(catalogueAccessReady) { "Accès aux catalogues en attente de synchronisation" }
        check(catalogueReady) { "Catalogues TV en attente" }
        check(imagesReady) { "Images Cloudflare en attente" }
        val deviceRows = remote.mapNotNull { (identity, row) ->
            val key = identity.removePrefix("profile_settings|")
            if (!identity.startsWith("profile_settings|") || !DeviceSync.accepts(key) || deleted(row)) null
            else key to (row.optLong("updatedAt"))
        }.toMap()
        val deviceKey = DeviceSync.key("TV", CloudflareTvAccountClient.installation)
        DeviceSync.report("$owner:$uuid", deviceKey, deviceRows) {
            requireSameProfile()
            CloudflareTvAccountClient.writeSync(uuid, "profile_settings", deviceKey,
                JSONObject().put("version", 1), revision(remote["profile_settings|$deviceKey"]))
        }
        requireSameProfile()
        health.succeeded(diagnosticKey, generation)
        } catch (cancelled: CancellationException) {
            health.cancelled(diagnosticKey); throw cancelled
        } catch (error: Exception) {
            health.failed(diagnosticKey); throw error
        } finally { health.cancelled(diagnosticKey) }
    }

    private fun revision(record: JSONObject?): Int = record?.optInt("revision") ?: 0
    private fun deleted(record: JSONObject): Boolean = record.optBoolean("deleted", false)
    private fun payload(record: JSONObject?): JSONObject? = record?.optJSONObject("payload")

    private suspend fun syncLibrary(profileId: Int, uuid: String, remote: Map<String, JSONObject>) {
        val before = library.getSyncState(profileId)
        val pendingDeletes = before.pendingDeleteKeys.mapTo(mutableSetOf()) {
            librarySyncIdentity(it.contentId, it.contentType)
        }
        for (item in before.pendingDeleteKeys) {
            val key = librarySyncIdentity(item.contentId, item.contentType)
            val record = remote["library|$key"]
            if (record != null && deleted(record)) continue
            CloudflareTvAccountClient.writeSync(uuid, "library", key,
                JSONObject().put("id", item.contentId).put("type", item.contentType),
                revision(record), deleted = true)
            activeScope()?.takeIf { it.endsWith(":$uuid") }?.let {
                recent.record(it, "library", key, payload(record)?.toString(), revision(record))
            }
        }
        for (item in before.items) {
            val key = librarySyncIdentity(item.id, item.type)
            if (key in pendingDeletes || key.length > 200) continue
            val record = remote["library|$key"]
            val remoteAdded = if (record != null && deleted(record)) {
                record.optLong("updatedAt", Long.MAX_VALUE)
            } else payload(record)?.optLong("savedAtEpochMs", Long.MIN_VALUE)
                ?: Long.MIN_VALUE
            if (record != null && (item.addedAt < remoteAdded ||
                (deleted(record) && item.addedAt == remoteAdded))) continue
            val itemData = JSONObject()
                .put("id", item.id).put("type", item.type)
                .put("name", item.name.take(500)).put("savedAtEpochMs", item.addedAt)
            fun text(key: String, value: String?, limit: Int = 8192) {
                value?.takeIf { it.isNotBlank() && it.length <= limit }?.let { itemData.put(key, it) }
            }
            text("poster", item.poster)
            text("banner", item.background)
            text("logo", item.logo)
            text("addonBaseUrl", item.addonBaseUrl)
            text("description", item.description, 8000)
            text("releaseInfo", item.releaseInfo, 500)
            text("imdbRating", item.imdbRating?.toString(), 20)
            itemData.put("genres", org.json.JSONArray(item.genres))
            itemData.put("posterShape", item.posterShape.name.lowercase().replaceFirstChar { it.titlecase() })
            val previous = payload(record)
            val outgoing = if (item.addedAt == remoteAdded && previous != null) {
                JSONObject(com.kovelyx.cloud.library.enrichLibraryMetadata(
                    kotlinx.serialization.json.Json.parseToJsonElement(previous.toString()) as kotlinx.serialization.json.JsonObject,
                    kotlinx.serialization.json.Json.parseToJsonElement(itemData.toString()) as kotlinx.serialization.json.JsonObject).toString())
            } else itemData
            if (previous?.toString() == outgoing.toString()) continue
            CloudflareTvAccountClient.writeSync(uuid, "library", key, outgoing, revision(record))
        }
        library.acknowledgePush(profileId, before.mutationRevision)
        val local = before.items.associateBy { librarySyncIdentity(it.id, it.type) }
        val pendingUpserts = before.pendingUpsertKeys.mapTo(mutableSetOf()) {
            librarySyncIdentity(it.contentId, it.contentType)
        }
        var cursor = before.deltaCursorEventId
        val events = mutableListOf<LibraryDeltaEvent>()
        for ((key, record) in remote) {
            if (!key.startsWith("library|")) continue
            val idKey = key.removePrefix("library|")
            if (idKey in pendingDeletes || idKey in pendingUpserts) continue
            val data = payload(record) ?: continue
            val item = SavedLibraryItem(
                id = data.optString("id"),
                type = data.optString("type"),
                name = data.optString("name"),
                poster = data.optString("poster").takeIf { it.isNotBlank() },
                posterShape = PosterShape.fromString(data.optString("posterShape")),
                background = data.optString("banner").takeIf { it.isNotBlank() },
                logo = data.optString("logo").takeIf { it.isNotBlank() },
                description = data.optString("description").takeIf { it.isNotBlank() },
                releaseInfo = data.optString("releaseInfo").takeIf { it.isNotBlank() },
                imdbRating = data.optString("imdbRating").toFloatOrNull(),
                genres = data.optJSONArray("genres")?.let { values -> (0 until values.length()).map { values.getString(it) } }.orEmpty(),
                addonBaseUrl = data.optString("addonBaseUrl").takeIf { it.isNotBlank() },
                addedAt = data.optLong("savedAtEpochMs", 0L)
            )
            if (item.id.isBlank() || item.type.isBlank()) continue
            val current = local[idKey]
            if (deleted(record) && current == null) continue
            if (deleted(record) && current != null &&
                current.addedAt > record.optLong("updatedAt", Long.MAX_VALUE)) continue
            if (!deleted(record) && current != null && current.addedAt > item.addedAt) continue
            val enriched = if (!deleted(record) && current?.addedAt == item.addedAt) current.copy(
                poster = current.poster ?: item.poster, background = current.background ?: item.background,
                logo = current.logo ?: item.logo, description = current.description ?: item.description,
                releaseInfo = current.releaseInfo ?: item.releaseInfo, imdbRating = current.imdbRating ?: item.imdbRating,
                genres = current.genres.ifEmpty { item.genres }, addonBaseUrl = current.addonBaseUrl ?: item.addonBaseUrl
            ) else item
            if (!deleted(record) && enriched == current) continue
            cursor += 1L
            events += LibraryDeltaEvent(cursor, if (deleted(record)) "delete" else "upsert", enriched)
        }
        if (events.isNotEmpty()) library.applyRemoteDelta(profileId, events)
    }

    private suspend fun syncProgress(profileId: Int, uuid: String, remote: Map<String, JSONObject>,
                                     deletedKeys: Set<String>) {
        val local = progress.getAllRawEntries(profileId)
        val updates = mutableMapOf<String, WatchProgress>()
        val removals = mutableMapOf<String, Long>()
        for ((key, record) in remote) {
            if (!key.startsWith("watch_progress|")) continue
            val localKey = key.removePrefix("watch_progress|")
            if (deleted(record)) {
                val existing = local[localKey]
                if (existing != null &&
                    record.optLong("updatedAt", Long.MAX_VALUE) >= existing.lastWatched) {
                    removals[localKey] = record.optLong("updatedAt", 0L)
                }
                continue
            }
            val data = payload(record) ?: continue
            val contentId = data.optString("parentMetaId")
            if (contentId.isBlank()) continue
            val season = data.optInt("seasonNumber").takeIf { data.has("seasonNumber") }
            val episode = data.optInt("episodeNumber").takeIf { data.has("episodeNumber") }
            val lastUpdated = data.optLong("lastUpdatedEpochMs")
            val existing = local[localKey]
            if (existing != null && existing.lastWatched >= lastUpdated) continue
            val canonical = if (season != null && episode != null) "${contentId}_s${season}e${episode}" else contentId
            if (canonical != localKey || lastUpdated <= 0L) continue
            updates[localKey] = WatchProgress(
                contentId = contentId,
                contentType = data.optString("parentMetaType", "movie"),
                name = data.optString("title"),
                poster = null, backdrop = null, logo = null,
                videoId = data.optString("videoId"),
                season = season, episode = episode, episodeTitle = null,
                position = data.optLong("lastPositionMs"),
                duration = data.optLong("durationMs"),
                lastWatched = lastUpdated
            )
        }
        progress.applyCloudHistory(profileId, updates, removals, local.keys)
        val writes = mutableListOf<CloudflareTvAccountClient.SyncWrite>()
        for ((key, item) in local) {
            if (key in deletedKeys) continue
            val cloudKey = key.take(200)
            if (cloudKey.isBlank()) continue
            val record = remote["watch_progress|$cloudKey"]
            val cloudDate = if (record != null && deleted(record)) {
                record.optLong("updatedAt", Long.MAX_VALUE)
            } else payload(record)?.optLong("lastUpdatedEpochMs", Long.MIN_VALUE)
                ?: Long.MIN_VALUE
            if (record != null && item.lastWatched <= cloudDate) continue
            val data = JSONObject()
                .put("contentType", item.contentType)
                .put("parentMetaId", item.contentId)
                .put("parentMetaType", item.contentType)
                .put("videoId", item.videoId)
                .put("title", item.name.take(500))
                .put("lastPositionMs", item.position)
                .put("durationMs", item.duration)
                .put("lastUpdatedEpochMs", item.lastWatched)
                .put("isCompleted", item.isCompleted())
            item.season?.let { data.put("seasonNumber", it) }
            item.episode?.let { data.put("episodeNumber", it) }
            writes += CloudflareTvAccountClient.SyncWrite("watch_progress", cloudKey, data, revision(record))
        }
        CloudflareTvAccountClient.writeSyncBatch(uuid, writes)
        mutations.acknowledgeProgressUpserts(local.filterKeys { it !in deletedKeys }, profileId)
    }

    private fun watchedKey(item: WatchedItem): String =
        "${item.contentType.trim()}:${item.contentId.trim()}:${item.season ?: -1}:${item.episode ?: -1}"

    private suspend fun syncWatched(profileId: Int, uuid: String, remote: Map<String, JSONObject>,
                                    deletedKeys: Set<String>) {
        val local = watched.getAllItems(profileId)
        val localByKey = local.associateBy(::watchedKey)
        val additions = mutableListOf<WatchedItem>()
        val removals = mutableListOf<Triple<String, Int?, Int?>>()
        for ((key, record) in remote) {
            if (!key.startsWith("watched_items|")) continue
            val localKey = key.removePrefix("watched_items|")
            if (deleted(record)) {
                val existing = localByKey[localKey]
                if (existing != null && existing.watchedAt <=
                    record.optLong("updatedAt", Long.MAX_VALUE)) {
                    removals += Triple(existing.contentId, existing.season, existing.episode)
                }
                continue
            }
            val data = payload(record) ?: continue
            val contentId = data.optString("id")
            if (contentId.isBlank()) continue
            val season = data.optInt("season").takeIf { data.has("season") }
            val episode = data.optInt("episode").takeIf { data.has("episode") }
            val at = data.optLong("markedAtEpochMs")
            val existing = localByKey[localKey]
            if (existing == null || at > existing.watchedAt) additions += WatchedItem(
                contentId = contentId, contentType = data.optString("type"),
                title = data.optString("name"),
                season = season, episode = episode, watchedAt = at
            )
        }
        if (additions.isNotEmpty() || removals.isNotEmpty()) {
            watched.applyRemoteChanges(additions, removals, profileId = profileId)
        }
        val writes = mutableListOf<CloudflareTvAccountClient.SyncWrite>()
        for (item in local) {
            val key = watchedKey(item)
            if (key in deletedKeys) continue
            if (key.length > 200) continue
            val record = remote["watched_items|$key"]
            val remoteTime = if (record != null && deleted(record)) {
                record.optLong("updatedAt", Long.MAX_VALUE)
            } else payload(record)?.optLong("markedAtEpochMs", Long.MIN_VALUE)
                ?: Long.MIN_VALUE
            if (record != null && item.watchedAt <= remoteTime) continue
            val data = JSONObject()
                .put("id", item.contentId).put("type", item.contentType)
                .put("name", item.title.take(500))
                .put("markedAtEpochMs", item.watchedAt)
            item.season?.let { data.put("season", it) }
            item.episode?.let { data.put("episode", it) }
            writes += CloudflareTvAccountClient.SyncWrite("watched_items", key, data, revision(record))
        }
        CloudflareTvAccountClient.writeSyncBatch(uuid, writes)
        mutations.acknowledgeWatchedUpserts(local.filter { watchedKey(it) !in deletedKeys }, profileId)
    }

    private companion object { const val TAG = "KovelyxTvD1Sync" }
}
