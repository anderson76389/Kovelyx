package com.kovelyx.maintenance.ui

import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlin.test.*

class SyncTransferTest {
    private data class Row(val id: String, val category: String = "watch", val deleted: Boolean = false)
    private fun key(row: Row) = row.category to row.id

    @Test fun smallDeltaOnlyMeasuresChangedRows() {
        val prior = mergeSyncRows(null, List(8000) { Row(it.toString()) }, ::key)
        var calls = 0
        val last = Row("42", deleted = true)
        val next = mergeSyncRows(prior, listOf(Row("42"), last), ::key) {
            calls++
            it.toString().length
        }
        assertEquals(1, calls)
        assertSame(last, next.rows[42])
        assertSame(prior.rows[43], next.rows[43])
        assertEquals(8000, next.rows.size)
        val full = mergeSyncRows(next, listOf(Row("42", "library")), ::key)
        assertEquals(8001, full.rows.size)
        assertNull(full.lengths)
    }

    @Test fun replacementCannotBypassRetentionLimit() {
        val prior = mergeSyncRows(null, listOf(Row("a"), Row("b")), ::key) { 2_000_000 }
        assertNotNull(prior.lengths)
        val next = mergeSyncRows(prior, listOf(Row("b")), ::key) { 2_000_001 }
        assertNull(next.lengths)
        assertEquals(2, next.rows.size)
    }

    @Test fun changeOfProfileStopsTheNextBatch() = runTest {
        var active = true
        val sent = mutableListOf<Int>()
        assertFailsWith<IllegalStateException> {
            sendSyncBatches((1..60).toList(), { check(active) }) {
                sent.addAll(it)
                active = false
            }
        }
        assertEquals((1..25).toList(), sent)
    }

    @Test fun cancellationAndTailBatchAreRespected() = runTest {
        val sizes = mutableListOf<Int>()
        launch {
            sendSyncBatches((1..51).toList(), {}) {
                sizes.add(it.size)
                cancel()
            }
        }.join()
        assertEquals(listOf(25), sizes)
        sizes.clear()
        sendSyncBatches((1..51).toList(), {}) { sizes.add(it.size) }
        assertEquals(listOf(25, 25, 1), sizes)
    }

    @Test fun cursorPagesMustAdvanceUntilACompleteTail() {
        assertEquals("2-41", checkProfilePage(0, 25, 25, "start", "2-41"))
        assertEquals("2-4101", checkProfilePage(25, 25, 50, "2-41", "2-4101"))
        assertEquals("", checkProfilePage(50, 2, null, "2-4101", null))
        assertEquals("", checkProfilePage(0, 25, 25, "start", null))
        assertEquals("", checkProfilePage(25, 25, 50, "", null))
        for (cursor in listOf("2-41", "1-ff", "2-4", null)) {
            assertFailsWith<IllegalStateException> { checkProfilePage(25, 25, 50, "2-41", cursor) }
        }
        assertFailsWith<IllegalStateException> { checkProfilePage(25, 8, null, "2-41", "2-42") }
        assertFailsWith<IllegalStateException> { checkProfilePage(0, 26, null, "", null) }
    }

    @Test fun deltaAndLegacyPageBoundariesMustBeUnambiguous() {
        assertTrue(checkDeltaPage(25, true))
        assertFalse(checkDeltaPage(0, false))
        assertFalse(checkDeltaPage(25, false))
        assertFailsWith<IllegalStateException> { checkDeltaPage(25, null) }
        assertFailsWith<IllegalStateException> { checkDeltaPage(24, true) }
        assertFailsWith<IllegalStateException> { checkDeltaPage(26, false) }
        assertFailsWith<IllegalStateException> { checkProfilePage(0, 25, null, "start", null, true) }
        assertFailsWith<IllegalStateException> { checkProfilePage(0, 25, 25, "start", "2-41", false) }
        assertEquals("", checkProfilePage(25, 0, null, "", null, false))
    }
}
