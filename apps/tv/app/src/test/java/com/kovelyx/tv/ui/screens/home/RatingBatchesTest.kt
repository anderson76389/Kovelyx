package com.kovelyx.tv.ui.screens.home

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class RatingBatchesTest {
    @Test fun overlappingRowsShareFourSlotsAndKeepMediaTypesSeparate() = runBlocking {
        val batches = RatingBatches()
        var active = 0
        var peak = 0
        var calls = 0
        val published = mutableListOf<Map<Pair<String, Int>, Int>>()
        val rows = List(2) { row ->
            launch {
                val titles = List(40) { (if (it % 2 == 0) "movie" else "series") to (it / 2 + row * 20) }
                batches.load(titles + titles, { it }, {
                    calls++
                    peak = maxOf(peak, ++active)
                    delay(1)
                    active--
                    it.second
                }) { published.add(it) }
            }
        }
        rows.forEach { it.join() }
        assertEquals(4, peak)
        assertEquals(80, calls)
        assertEquals(20, published.size)
        assertEquals(80, published.flatMap { it.keys }.distinct().size)
    }

    @Test fun movingAwayStopsOldWorkAndReleasesSlots() = runBlocking {
        val batches = RatingBatches()
        val started = CompletableDeferred<Unit>()
        var calls = 0
        val row = launch {
            batches.load((1..80).toList(), { it }, {
                calls++
                started.complete(Unit)
                delay(60_000)
                it
            }) { fail("Detached row was published") }
        }
        started.await()
        row.cancelAndJoin()
        assertTrue(calls in 1..4)
        val results = mutableListOf<Int>()
        batches.load((1..7).toList(), { it }, { it.takeIf { id -> id != 3 } }) { results.addAll(it.values) }
        assertEquals(listOf(1, 2, 4, 5, 6, 7), results)
    }
}
