package com.kovelyx.maintenance.ui

import kotlinx.coroutines.test.runTest
import kotlin.test.*

class DeviceSyncTest {
    @Test fun isolatedAndThrottled() = runTest {
        val pc = DeviceSync.key("PC", "abcdefghijkl")
        val tv = DeviceSync.key("TV", "mnopqrstuvwx")
        var count = 0
        val rows = mapOf(tv to 2_000_000L, "untrusted" to 1L)
        for (now in listOf(2_000_000L, 2_500_000L, 2_900_000L))
            DeviceSync.report("a:1", pc, rows, now) { count++ }
        assertEquals(2, count)
        val view = DeviceSync.describe("a:1", 2_900_000L)
        assertTrue("PC" in view && "TV" in view && "15 min" in view)
        assertFalse("untrusted" in view || "abcdefghijkl" in view)
        assertFalse("TV" in DeviceSync.describe("a:2"))
        assertFalse("TV" in DeviceSync.describe("b:1"))
        DeviceSync.report("a:3", pc, emptyMap(), 4_000_000L) { error("offline") }
        assertFalse("PC" in DeviceSync.describe("a:3"))
    }

    @Test fun exactRevisionAndExpiry() = runTest {
        var clock = 0L
        val undo = RecentDeletes { clock }
        undo.record("a:1", "watch_progress", "movie", "data", 4)
        val entry = assertNotNull(undo.latest("a:1"))
        assertNull(undo.latest("a:2"))
        var called = false
        undo.recover("b:1", entry) { called = true }
        assertFalse(called)
        val remote = 6
        val refused = undo.recover("a:1", entry) { check(it.revision == remote) }
        assertTrue("refusée" in refused)
        assertSame(entry, undo.latest("a:1"))
        undo.recover("a:1", entry) { assertEquals(5, it.revision) }
        assertNull(undo.latest("a:1"))
        undo.record("a:1", "watched_items", "movie", "data", 7)
        clock = 600_000L
        assertNull(undo.latest("a:1"))
    }
}
