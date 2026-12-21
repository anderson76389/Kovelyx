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

private val profileCursorFormat = Regex("[0-7]-(?:[0-9a-f]{2}){1,800}")

/** Delta v1 always carries an explicit end marker. Never commit a truncated snapshot. */
internal fun checkDeltaPage(count: Int, partial: Boolean?): Boolean {
    val more = checkNotNull(partial) { "Fin de delta Cloudflare indéterminée" }
    check(count in 0..25 && (!more || count == 25)) { "Delta Cloudflare incomplet" }
    return more
}

/** Legacy endpoints may omit cursors. Once a cursor is used it must advance. */
internal fun checkProfilePage(
    offset: Int, count: Int, next: Int?, currentCursor: String, nextCursor: String?, partial: Boolean? = null
): String {
    check(count in 0..25 && offset in 0..100_000 && offset + count <= 100_000) {
        "Taille de page Cloudflare invalide"
    }
    check(partial == null || partial == (next != null)) { "Fin de page Cloudflare contradictoire" }
    if (next == null) {
        check(nextCursor == null) { "Dernière page Cloudflare incohérente" }
        return ""
    }
    check(next == offset + 25 && count == 25 && next < 100_000) { "Pagination Cloudflare invalide" }
    if (nextCursor == null) {
        check(currentCursor.isEmpty() || currentCursor == "start") { "Curseur de profil manquant" }
        return ""
    }
    check(profileCursorFormat.matches(nextCursor) &&
        (currentCursor == "start" || currentCursor.isNotEmpty() && nextCursor > currentCursor)) {
        "Curseur de profil invalide ou répété"
    }
    return nextCursor
}
