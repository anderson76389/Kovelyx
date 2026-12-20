package com.kovelyx.cloud.catalogues

import kotlinx.coroutines.test.runTest
import kotlin.test.*
import kotlin.time.Duration.Companion.hours
import kotlin.time.TestTimeSource

class RecentPublicTitlesTest {
    @Test fun outagePreservesExactArchiveOrderWithoutRequests() = runTest {
        val recent = RecentPublicTitles<String>()
        val slice = checkNotNull(bundledSlice(8659010, 0, 20) { id, type -> id to type })
        for ((id, type) in slice.items.reversed()) recent.remember("fr", type, id, "title-$id")
        assertEquals(slice.items.map { "title-${it.first}" }, hydrateInOrder(slice.items) { (id, type) ->
            recent.resolve("fr", type, id) { error("Offline") }
        })
        assertNull(hydrateInOrder(slice.items) { (id, type) ->
            recent.resolve("en", type, id) { null }
        })
    }

    @Test fun boundedByTypeLanguageCapacityAndAge() = runTest {
        val clock = TestTimeSource()
        val recent = RecentPublicTitles<String>(2, clock::markNow)
        recent.remember("fr", "movie", 42, "A")
        assertNull(recent.resolve("fr", "tv", 42) { null })
        assertNull(recent.resolve("en", "movie", 42) { null })
        assertEquals("B", recent.resolve("fr", "tv", 42) { "B" })
        assertEquals("A", recent.resolve("fr", "movie", 42) { null })
        recent.remember("fr", "movie", 43, "C")
        assertNull(recent.resolve("fr", "tv", 42) { null })
        clock += 6.hours
        assertNull(recent.resolve("fr", "movie", 42) { null })
        assertEquals("D", recent.resolve("fr", "movie", 42) { "D" })
    }
}
