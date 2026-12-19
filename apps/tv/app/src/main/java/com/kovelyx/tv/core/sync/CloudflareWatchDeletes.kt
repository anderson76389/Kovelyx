package com.kovelyx.tv.core.sync

import com.kovelyx.tv.domain.model.WatchedMutationKey

internal data class CloudflareDeleteRow(
    val itemKey: String,
    val revision: Int,
    val deleted: Boolean,
    val contentId: String = "",
    val season: Int? = null,
    val episode: Int? = null,
    val activityAt: Long = 0L
)

internal data class CloudflareDeletedKeys(
    val progress: Set<String>,
    val watched: Set<String>
)

/** Flush the existing durable TV outbox before applying the snapshot that predates these deletes. */
internal suspend fun flushCloudflareWatchDeletes(
    profileId: Int,
    mutations: WatchStateMutationStore,
    progressRows: Map<String, CloudflareDeleteRow>,
    watchedRows: List<CloudflareDeleteRow>,
    write: suspend (category: String, key: String, revision: Int) -> Unit
): CloudflareDeletedKeys {
    val progressDeletes = mutations.progressDeleteTimes(profileId)
    val suppressed = mutableSetOf<String>()
    for ((key, time) in progressDeletes) {
        if (key.isBlank() || key.length > 200) continue
        val row = progressRows[key]
        if (time > 0 && row != null && !row.deleted && row.activityAt > time) continue
        if (row?.deleted != true) write("watch_progress", key, row?.revision ?: 0)
        suppressed += key
    }
    mutations.acknowledgeProgressDeletes(progressDeletes, profileId)
    val watchedKeys = mutableSetOf<String>()
    val watchedDeletes = mutations.watchedDeleteTimes(profileId)
    if (watchedDeletes.isNotEmpty()) {
        val replayed = mutations.pendingWatchedUpserts(profileId)
        for (row in watchedRows) {
            val episode = WatchedMutationKey(row.contentId, row.season, row.episode)
            val series = WatchedMutationKey(row.contentId, null, null)
            // A whole-show removal and an episode removal can target the same revision.
            val time = maxOf(watchedDeletes[episode] ?: -1L, watchedDeletes[series] ?: -1L)
            if (time < 0L || row.itemKey in watchedKeys) continue
            if (time > 0L && !row.deleted && row.activityAt > time) continue
            // An episode watched again offline must be published before any newer tombstone.
            if ((replayed[episode]?.watchedAt ?: 0L) > time) continue
            if (!row.deleted) write("watched_items", row.itemKey, row.revision)
            watchedKeys += row.itemKey
        }
    }
    mutations.acknowledgeWatchedDeletes(watchedDeletes, profileId)
    return CloudflareDeletedKeys(suppressed, watchedKeys)
}
