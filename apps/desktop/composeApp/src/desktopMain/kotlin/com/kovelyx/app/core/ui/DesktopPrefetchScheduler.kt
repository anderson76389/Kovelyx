@file:OptIn(InternalComposeUiApi::class)

package com.kovelyx.app.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.InternalComposeUiApi
import androidx.compose.ui.platform.LocalPlatformPrefetchScheduler
import androidx.compose.ui.platform.PlatformPrefetchRequest
import androidx.compose.ui.platform.PlatformPrefetchRequestScope
import androidx.compose.ui.platform.PlatformPrefetchScheduler
import java.awt.EventQueue

/**
 * Prepares the next row of a list before it scrolls into view.
 *
 * Android does this while a frame is idle, but Compose for Desktop ships a scheduler that ignores
 * every request: a whole row of posters is then built in the very frame that shows it. This one
 * works in short slices on the UI thread and goes back to the end of the event queue between two
 * slices, so input and rendering keep their turn.
 */
internal class DesktopPrefetchScheduler(
    private val nanoTime: () -> Long = System::nanoTime,
    private val post: (Runnable) -> Unit = EventQueue::invokeLater,
) : PlatformPrefetchScheduler {
    private val highPriority = ArrayDeque<PlatformPrefetchRequest>()
    private val lowPriority = ArrayDeque<PlatformPrefetchRequest>()
    private val followUps = ArrayDeque<() -> Unit>()
    private var inSlice = false
    private var posted = false
    private var budgetNanos = SliceNanos
    private var sliceEndNanos = 0L

    private val scope = object : PlatformPrefetchRequestScope {
        override fun availableTimeNanos(): Long = (sliceEndNanos - nanoTime()).coerceAtLeast(0L)
    }

    override fun scheduleHighPriorityPrefetch(request: PlatformPrefetchRequest) {
        highPriority.addLast(request)
        postSlice()
    }

    override fun scheduleLowPriorityPrefetch(request: PlatformPrefetchRequest) {
        lowPriority.addLast(request)
        postSlice()
    }

    /** Runs [work] now, or in a later slice when an item is being prepared ahead of time. */
    fun runAfterPreparation(work: () -> Unit) {
        if (inSlice) followUps.addLast(work) else work()
    }

    private fun postSlice() {
        if (posted) return
        posted = true
        post(::runSlice)
    }

    private fun runSlice() {
        posted = false
        val start = nanoTime()
        sliceEndNanos = start + budgetNanos
        var outOfTime = false
        while (followUps.isNotEmpty() && nanoTime() < sliceEndNanos) followUps.removeFirst()()
        if (nanoTime() >= sliceEndNanos) outOfTime = true
        inSlice = true
        try {
            while (!outOfTime) {
                val queue = if (highPriority.isNotEmpty()) highPriority else lowPriority
                val request = queue.firstOrNull() ?: break
                val hasMoreWork = with(request) { scope.execute() }
                if (hasMoreWork) outOfTime = true else queue.remove(request)
                if (nanoTime() >= sliceEndNanos) outOfTime = true
            }
        } finally {
            inSlice = false
        }
        // A request that refuses a slice expects to need longer than it: offer more next time, so
        // that a slow PC still makes progress instead of asking again forever.
        budgetNanos = if (outOfTime && nanoTime() - start < SliceNanos / 4) {
            (budgetNanos * 2).coerceAtMost(MaxSliceNanos)
        } else {
            SliceNanos
        }
        if (followUps.isNotEmpty() || highPriority.isNotEmpty() || lowPriority.isNotEmpty()) postSlice()
    }

    private companion object {
        const val SliceNanos = 4_000_000L
        const val MaxSliceNanos = 64_000_000L
    }
}

internal val desktopPrefetchScheduler = DesktopPrefetchScheduler()

@Composable
internal fun ProvideDesktopPrefetch(content: @Composable () -> Unit) {
    CompositionLocalProvider(
        LocalPlatformPrefetchScheduler provides desktopPrefetchScheduler,
        content = content,
    )
}
