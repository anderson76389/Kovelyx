package com.kovelyx.tv.ui.util

import kotlinx.coroutines.delay

/** One cancellable timer per hold, independent of the remote's repeat rate. */
internal suspend fun awaitDpadIdle(timeoutMs: Long, elapsedMs: () -> Long) {
    while (true) {
        val remaining = timeoutMs - elapsedMs().coerceAtLeast(0L)
        if (remaining <= 0L) return
        delay(remaining)
    }
}
