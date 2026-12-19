package com.kovelyx.tv.core.sync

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
    for ((pending, time) in watchedDeletes) {
        val matching = watchedRows.filter { row ->
            row.contentId == pending.contentId &&
                ((pending.season == null && pending.episode == null) ||
                    (row.season == pending.season && row.episode == pending.episode))
        }
        for (row in matching) {
            if (time > 0 && !row.deleted && row.activityAt > time) continue
            if (!row.deleted) write("watched_items", row.itemKey, row.revision)
            watchedKeys += row.itemKey
        }
    }
    mutations.acknowledgeWatchedDeletes(watchedDeletes, profileId)
    return CloudflareDeletedKeys(suppressed, watchedKeys)
}
