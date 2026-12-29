@file:OptIn(InternalComposeUiApi::class)

package com.kovelyx.app.core.ui

import androidx.compose.ui.InternalComposeUiApi
import androidx.compose.ui.platform.PlatformPrefetchRequest
import androidx.compose.ui.platform.PlatformPrefetchRequestScope
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class DesktopPrefetchSchedulerTest {
    private var now = 0L
    private val posted = ArrayDeque<Runnable>()
    private val scheduler = DesktopPrefetchScheduler(nanoTime = { now }, post = { posted.addLast(it) })

    private fun request(body: PlatformPrefetchRequestScope.() -> Boolean) = object : PlatformPrefetchRequest {
        override fun PlatformPrefetchRequestScope.execute(): Boolean = body()
    }

    @Test fun `long work gives the event queue back between two slices`() {
        var steps = 0
        scheduler.scheduleLowPriorityPrefetch(request { now += 3_000_000L; ++steps < 4 })
        var slices = 0
        while (posted.isNotEmpty()) { posted.removeFirst().run(); slices++ }
        assertEquals(4, steps)
        assertEquals(4, slices)
    }

    @Test fun `a request larger than a slice still runs`() {
        val needed = 30_000_000L
        var done = false
        scheduler.scheduleLowPriorityPrefetch(request {
            if (availableTimeNanos() > needed) { done = true; false } else true
        })
        repeat(10) { posted.removeFirstOrNull()?.run() }
        assertTrue(done)
        assertTrue(posted.isEmpty())
    }

    @Test fun `work started by a prepared item waits for its own slice`() {
        val order = mutableListOf<String>()
        scheduler.runAfterPreparation { order += "on screen" }
        scheduler.scheduleLowPriorityPrefetch(request {
            repeat(3) { scheduler.runAfterPreparation { order += "image"; now += 3_000_000L } }
            order += "row"
            false
        })
        posted.removeFirst().run()
        assertEquals(listOf("on screen", "row"), order)
        posted.removeFirst().run()
        assertEquals(listOf("on screen", "row", "image", "image"), order)
        posted.removeFirst().run()
        assertEquals(5, order.size)
        assertTrue(posted.isEmpty())
    }

    @Test fun `urgent rows go first`() {
        val order = mutableListOf<String>()
        scheduler.scheduleLowPriorityPrefetch(request { order += "low"; false })
        scheduler.scheduleHighPriorityPrefetch(request { order += "high"; false })
        while (posted.isNotEmpty()) posted.removeFirst().run()
        assertEquals(listOf("high", "low"), order)
    }
}
