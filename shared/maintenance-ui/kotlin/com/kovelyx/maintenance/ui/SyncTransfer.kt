package com.kovelyx.maintenance.ui

import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

/** Callers keep the rows read-only for the lifetime of the delta snapshot. */
internal class SyncRows<T>(val rows: List<T>, val lengths: IntArray?)

internal fun <T> mergeSyncRows(
    prior: SyncRows<T>?,
    changed: List<T>,
    key: (T) -> Pair<String, String>,
    measure: (T) -> Int = { it.toString().length }
): SyncRows<T> {
    val byKey = linkedMapOf<Pair<String, String>, T>()
    prior?.rows?.forEach { byKey[key(it)] = it }
    changed.forEach { byKey[key(it)] = it }
    val rows = byKey.values.toList()
    // Oversized profiles are returned in full but never retained between syncs.
    if (rows.size > 8000) return SyncRows(rows, null)
    val lengths = IntArray(rows.size)
    var total = 0L
    for (i in rows.indices) {
        // Linked maps preserve positions on replacement. Only reused objects qualify.
        val length = if (prior?.lengths != null && i < prior.rows.size && prior.rows[i] === rows[i]) {
            prior.lengths[i]
        } else {
            measure(rows[i])
        }
        total += length
        if (total > 4_000_000L) return SyncRows(rows, null)
        lengths[i] = length
    }
    return SyncRows(rows, lengths)
}

/** Recheck the initiating profile between network calls, including legacy writes. */
internal suspend fun <T> sendSyncBatches(
    items: List<T>,
    guard: () -> Unit,
    send: suspend (List<T>) -> Unit
) {
    for (start in items.indices step 25) {
        currentCoroutineContext().ensureActive()
        guard()
        send(items.subList(start, minOf(start + 25, items.size)))
    }
    currentCoroutineContext().ensureActive()
    guard()
}
