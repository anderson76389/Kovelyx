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
}
