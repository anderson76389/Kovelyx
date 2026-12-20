package com.kovelyx.tv.ui.screens.home

import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit

/** Shared by focus changes and late catalogue updates in one HomeViewModel. */
internal class RatingBatches {
    private val slots = Semaphore(4)

    suspend fun <T, K, R : Any> load(
        items: List<T>,
        key: (T) -> K,
        fetch: suspend (T) -> R?,
        publish: (Map<K, R>) -> Unit
    ) = coroutineScope {
        val seen = HashSet<K>()
        val pending = ArrayList<T>(4)
        suspend fun flush() {
            val results = pending.map { item ->
                async {
                    slots.withPermit {
                        ensureActive()
                        fetch(item)?.let { key(item) to it }
                    }
                }
            }.awaitAll().filterNotNull()
            ensureActive()
            if (results.isNotEmpty()) publish(results.toMap())
            pending.clear()
        }
        for (item in items) {
            ensureActive()
            if (seen.add(key(item))) pending.add(item)
            if (pending.size == 4) flush()
        }
        if (pending.isNotEmpty()) flush()
    }
}
