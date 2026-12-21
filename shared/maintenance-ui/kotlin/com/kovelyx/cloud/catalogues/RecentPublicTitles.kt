package com.kovelyx.cloud.catalogues

import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.time.TimeMark
import kotlin.time.TimeSource
import kotlin.time.Duration.Companion.hours

/**
 * Only public TMDB title metadata is retained, in memory. An archive still
 * supplies membership and order. Primary list responses always win.
 */
internal class RecentPublicTitles<T : Any>(
    private val capacity: Int = 400,
    private val now: () -> TimeMark = { TimeSource.Monotonic.markNow() }
) {
    private data class Key(val language: String, val mediaType: String, val id: Int)
    private class Entry<T>(val value: T, val loaded: TimeMark)
    private val mutex = Mutex()
    private val entries = linkedMapOf<Key, Entry<T>>()

    suspend fun remember(language: String, type: String?, id: Int, title: T) {
        if (id <= 0 || (type != "tv" && type != "movie")) return
        val key = Key(language, type, id)
        mutex.withLock {
            entries.remove(key)
            entries[key] = Entry(title, now())
            if (entries.size > capacity) entries.remove(entries.keys.first())
        }
    }

    suspend fun resolve(language: String, type: String, id: Int, fetch: suspend () -> T?): T? {
        val key = Key(language, type, id)
        mutex.withLock {
            val entry = entries.remove(key)
            if (entry != null && entry.loaded.elapsedNow() < 6.hours) {
                entries[key] = entry
                return entry.value
            }
        }
        // Never hold the cache lock while waiting for the network.
        val fresh = fetch() ?: return null
        remember(language, type, id, fresh)
        return fresh
    }
}
