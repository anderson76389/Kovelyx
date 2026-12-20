package com.kovelyx.cloud.catalogues

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull

internal data class ArchiveSlice<T>(
    val digest: String,
    val total: Int,
    val next: Int?,
    val items: List<T>,
)

// Original list lookup always happens first. Allow a newer archive to win,
// but reserve most of the existing 20-second budget for loading the titles.
internal suspend fun <P : Any> preferRemoteArchive(
    remote: suspend () -> P?,
    validate: (P) -> Boolean,
    bundled: () -> P?,
): P? {
    val page = try {
        withTimeoutOrNull(3_000L) { remote()?.takeIf(validate) }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }
    return page ?: bundled()?.takeIf(validate)
}

// Decode only the requested page. The ID and type occupy five base36 digits.
// The build verifies the SHA and round-trips every entry before publication.
internal fun <T> bundledSlice(
    id: Int, offset: Int, limit: Int, item: (Int, String) -> T,
): ArchiveSlice<T>? {
    val row = bundledTmdbRow(id) ?: return null
    if (offset < 0 || limit <= 0 || row.length < 64 || (row.length - 64) % 5 != 0) return null
    val total = (row.length - 64) / 5
    val count = (total - offset).coerceIn(0, limit)
    val items = List(count) { index ->
        val start = 64 + (offset + index) * 5
        val packed = row.substring(start, start + 5).toInt(36)
        item(packed / 2, if (packed % 2 == 0) "movie" else "tv")
    }
    return ArchiveSlice(row.substring(0, 64), total, (offset + count).takeIf { it < total }, items)
}

// A slow title occupies one slot without blocking the next group. Stop
// scheduling on a missing title and never surface a partial or reordered page.
internal suspend fun <I, T : Any> hydrateInOrder(
    items: List<I>, load: suspend (I) -> T?,
): List<T>? = coroutineScope {
    if (items.isEmpty()) return@coroutineScope emptyList()
    val lock = Mutex()
    var next = 0
    val result = MutableList<T?>(items.size) { null }
    List(minOf(4, items.size)) {
        async {
            while (true) {
                ensureActive()
                val index = lock.withLock {
                    if (next >= items.size) return@async
                    next++
                }
                val value = load(items[index])
                lock.withLock {
                    if (value == null) next = items.size
                    result[index] = value
                }
            }
        }
    }.awaitAll()
    if (result.contains(null)) null else result.requireNoNulls()
}
