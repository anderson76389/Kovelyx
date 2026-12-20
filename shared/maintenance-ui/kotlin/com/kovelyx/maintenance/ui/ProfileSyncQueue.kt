package com.kovelyx.maintenance.ui

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/** A reused local profile number must never inherit an old account's retry. */
internal data class SyncTarget(val owner: String, val profile: Int, val cloud: String?)

/**
 * One pending task per account + profile. A quota wait for A never blocks B.
 * The client's mutex still serializes network reconciliation. New requests are
 * coalesced, and an edit during a write always schedules one subsequent pull.
 */
internal class ProfileSyncQueue(
    private val scope: CoroutineScope,
    private val active: (SyncTarget) -> Boolean,
    private val sync: suspend (SyncTarget) -> Unit
) {
    private val tasks = MutableStateFlow<Map<SyncTarget, Any>>(emptyMap())

    fun request(target: SyncTarget) {
        if (target.owner.isBlank() || !active(target)) return
        val ticket = Any()
        while (true) {
            val before = tasks.value
            if (tasks.compareAndSet(before, before + (target to ticket))) {
                if (target !in before) scope.launch { run(target) }
                return
            }
        }
    }

    private fun finish(target: SyncTarget, ticket: Any): Boolean {
        while (true) {
            val current = tasks.value
            if (current[target] !== ticket) return false
            if (tasks.compareAndSet(current, current - target)) return true
        }
    }

    private suspend fun run(target: SyncTarget) {
        var wait = 10_000L
        var retry = 2_000L
        while (true) {
            delay(wait)
            val ticket = tasks.value[target] ?: return
            if (active(target)) {
                try {
                    sync(target)
                    retry = 2_000L
                } catch (error: Exception) {
                    // A request timeout may cancel a child, not this worker.
                    currentCoroutineContext().ensureActive()
                    if (active(target)) {
                        val message = error.message.orEmpty()
                        val quota = "HTTP 429" in message || message.contains("quota", ignoreCase = true)
                        if (quota) retry = maxOf(retry, 900_000L)
                        wait = retry
                        retry = (retry * 2).coerceAtMost(if (retry >= 900_000L) 3_600_000L else 60_000L)
                        continue
                    }
                }
            }
            if (finish(target, ticket)) return
            wait = 10_000L
        }
    }
}
