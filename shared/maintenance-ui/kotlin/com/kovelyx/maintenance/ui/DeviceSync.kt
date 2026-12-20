package com.kovelyx.maintenance.ui

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlin.time.Clock

/** No device names, session IDs, content IDs or media URLs in heartbeat records. */
internal object DeviceSync {
    private const val prefix = "device_sync_v1_"
    private const val interval = 900_000L
    private val format = Regex("device_sync_v1_(PC|Mobile|TV)_([A-Za-z0-9_-]{12})")
    private val snapshots = MutableStateFlow<Map<String, List<Pair<String, Long>>>>(emptyMap())
    fun key(kind: String, id: String) = prefix + kind + "_" + id.takeLast(12)
    fun accepts(key: String) = format.matches(key)

    suspend fun report(scope: String, local: String, remote: Map<String, Long>,
        now: Long = Clock.System.now().toEpochMilliseconds(), send: suspend () -> Unit) {
        if (!accepts(local)) return
        val valid = remote.filter { (k, t) -> accepts(k) && t > 0 && t <= now + interval }
        val last = maxOf(valid[local] ?: 0L, snapshots.value[scope]?.firstOrNull { it.first == local }?.second ?: 0L)
        var success = last
        if (last == 0L || now - last >= interval) {
            try { send(); success = now }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { /* A missing status update must not block playback sync. */ }
        }
        val rows = (valid + (local to success)).toList().filter { it.second > 0 }
            .sortedByDescending { it.second }.take(12)
        snapshots.update { (it - scope).toList().takeLast(23).toMap() + (scope to rows) }
    }

    fun describe(scope: String?, now: Long = Clock.System.now().toEpochMilliseconds()): String {
        val rows = scope?.let { snapshots.value[it] }.orEmpty()
        if (rows.isEmpty()) return "\nAppareils · en attente du premier échange"
        return "\nAppareils du profil · dernier échange signalé (intervalle 15 min)" +
            rows.joinToString("") { (key, time) ->
                val minutes = (now - time).coerceAtLeast(0) / 60_000
                val ago = when {
                    minutes < 1 -> "moins d’une minute"
                    minutes < 60 -> "$minutes min"
                    minutes < 1440 -> "${minutes / 60} h"
                    else -> "${minutes / 1440} j"
                }
                "\n" + key.removePrefix(prefix).substringBefore('_') + " · " + key.takeLast(4) + " · il y a " + ago
            }
    }
}

/** Process-local only. A restore is a conditional write against the exact deletion revision. */
internal class RecentDeletes(private val now: () -> Long = { Clock.System.now().toEpochMilliseconds() }) {
    data class Entry(val scope: String, val category: String, val key: String, val payload: String,
        val revision: Int, val time: Long)
    private val entries = MutableStateFlow<List<Entry>>(emptyList())
    private fun current(entry: Entry) = now() - entry.time in 0L until 600_000L

    fun record(scope: String, category: String, key: String, payload: String?, previous: Int) {
        if (payload == null || previous <= 0 || category !in setOf("watch_progress", "watched_items", "library")) return
        val entry = Entry(scope, category, key, payload, previous + 1, now())
        entries.update { rows -> rows.filter { current(it) &&
            (it.scope != scope || it.category != category || it.key != key) }.takeLast(19) + entry }
    }

    fun latest(scope: String): Entry? {
        entries.update { it.filter(::current) }
        return entries.value.lastOrNull { it.scope == scope }
    }

    suspend fun recover(scope: String, entry: Entry, write: suspend (Entry) -> Unit): String {
        if (latest(scope) !== entry) return "Profil ou suppression modifié. Actualise le diagnostic."
        try { write(entry) }
        catch (e: CancellationException) { throw e }
        catch (_: Exception) { return "Restauration refusée. Vérifie la connexion et les changements récents." }
        entries.update { it - entry }
        return "Élément restauré. Synchronisation demandée."
    }
}
