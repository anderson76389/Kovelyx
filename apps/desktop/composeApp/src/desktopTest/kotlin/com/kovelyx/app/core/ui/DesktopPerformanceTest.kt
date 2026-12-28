package com.kovelyx.app.core.ui

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class DesktopPerformanceTest {
    private val gib = 1024L * 1024 * 1024

    @Test fun `8 GB laptops and four-thread processors are modest PCs`() {
        assertTrue(isLowPowerPc(maxHeapBytes = 2 * gib, processors = 8))
        assertTrue(isLowPowerPc(maxHeapBytes = 4 * gib, processors = 4))
        assertFalse(isLowPowerPc(maxHeapBytes = 4 * gib, processors = 8))
    }

    @Test fun `modest PCs load 1280 px backdrops without touching logos or other hosts`() {
        assertEquals(
            "https://image.tmdb.org/t/p/w1280/abc.jpg",
            lowPowerBackdropUrl("https://image.tmdb.org/t/p/original/abc.jpg"),
        )
        listOf(
            "https://image.tmdb.org/t/p/original/logo.png",
            "https://image.tmdb.org/t/p/w500/abc.jpg",
            "https://example.org/t/p/original/abc.jpg",
        ).forEach { assertEquals(it, lowPowerBackdropUrl(it)) }
    }
}
