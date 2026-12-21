package com.kovelyx.tv.core.tmdb

import com.kovelyx.cloud.catalogues.PublicTitle
import com.kovelyx.cloud.catalogues.PublicTitlePages
import com.kovelyx.cloud.catalogues.TitleStorage
import kotlinx.coroutines.test.runTest
import org.junit.Test
import org.junit.Assert.*

class MaCollectionArchiveTest {
    @Test fun disconnectedPagesPreserveOrderLanguageExpiryAndLastPage() = runTest {
        val previous = PublicTitlePages.storage.value
        var now = 100L
        val files = mutableMapOf<Int, String>()
        PublicTitlePages.storage.value = object : TitleStorage {
            override fun nowMs() = now
            override suspend fun read(slot: Int) = files[slot]
            override suspend fun replace(slot: Int, json: String) { files[slot] = json }
        }
        try {
            val id = 8659010
            for (page in 1..3) {
                val start = (page - 1) * 20
                val snapshot = checkNotNull(MaCollectionArchive.snapshot(id, start) { null })
                val titles = snapshot.items.map {
                    PublicTitle(it.mediaId, it.mediaType, "Titre ${it.mediaId}", null, null, null, null, null)
                }
                PublicTitlePages.save(id, start, "fr-FR", titles)
                val saved = checkNotNull(MaCollectionArchive.offlinePage(id, page, "fr-FR"))
                assertEquals(titles, saved.titles)
                assertEquals(page < 3, saved.hasMore)
                assertNull(MaCollectionArchive.offlinePage(id, page, "en-US"))
            }
            assertNull(MaCollectionArchive.offlinePage(id, 4, "fr-FR"))
            assertNull(MaCollectionArchive.offlinePage(44, 1, "fr-FR"))
            now += 48 * 60 * 60 * 1000L
            assertNull(MaCollectionArchive.offlinePage(id, 1, "fr-FR"))
        } finally {
            PublicTitlePages.storage.value = previous
        }
    }

    @Test fun archivedIdsAndPagination() {
        assertEquals(0, MaCollectionArchive.offset(8659010, 1))
        assertEquals(20, MaCollectionArchive.offset(8659010, 2))
        assertEquals(0, MaCollectionArchive.offset(8690687, 1))
        assertTrue(MaCollectionArchive.tryEmptyPage(8690687, 1))
        assertFalse(MaCollectionArchive.tryEmptyPage(8690687, 2))
        assertFalse(MaCollectionArchive.tryEmptyPage(44, 1))
        assertNull(MaCollectionArchive.offset(8690688, 1))
        assertNull(MaCollectionArchive.offset(44, 1))
        assertNull(MaCollectionArchive.offset(8659010, Int.MAX_VALUE))
    }

    @Test fun verifiesMembershipAndOrderBeforeHydration() = runTest {
        val items = listOf(MaCollectionArchiveItem(21, "tv"), MaCollectionArchiveItem(7, "movie"))
        val page = MaCollectionArchivePage(1, 8659010, "a".repeat(64), true, 2, 0, 20, null, items)
        assertTrue(MaCollectionArchive.validate(8659010, 0, page))
        assertFalse(MaCollectionArchive.validate(8659011, 0, page))
        assertFalse(MaCollectionArchive.validate(8659010, 0, page.copy(items = items + items.first())))
        assertFalse(MaCollectionArchive.validate(8659010, 0, page.copy(total = 3)))
        assertFalse(MaCollectionArchive.validate(8659010, 0, page.copy(nextOffset = 20)))
        assertEquals(listOf("tv:21", "movie:7"), MaCollectionArchive.hydrate(page) { "${it.mediaType}:${it.mediaId}" })
        assertNull(MaCollectionArchive.hydrate(page) { if (it.mediaId == 21) "ok" else null })
    }

    @Test fun bundledPagesSurviveOutageWithoutWrappingOrReplacingValidData() = runTest {
        val first = checkNotNull(MaCollectionArchive.snapshot(8659010, 0) { error("offline") })
        assertEquals(59, first.total)
        assertEquals(20, first.items.size)
        assertEquals(20, first.nextOffset)
        assertEquals(MaCollectionArchiveItem(705861, "movie"), first.items.first())
        val second = checkNotNull(MaCollectionArchive.snapshot(8659010, 20) { first })
        assertEquals(396398, second.items.first().mediaId)
        val last = checkNotNull(MaCollectionArchive.snapshot(8659010, 40) { null })
        assertEquals(19, last.items.size)
        assertEquals(1416702, last.items.last().mediaId)
        assertNull(last.nextOffset)
        assertTrue(checkNotNull(MaCollectionArchive.snapshot(8659010, 60) { null }).items.isEmpty())
        assertNull(MaCollectionArchive.snapshot(44, 0) { first })
        assertNull(MaCollectionArchive.snapshot(8659010, -20) { first })
        val newer = first.copy(items = first.items.reversed())
        assertEquals(newer, MaCollectionArchive.snapshot(8659010, 0) { newer })
        val local = checkNotNull(MaCollectionArchive.snapshot(8690687, 0) {
            kotlinx.coroutines.delay(60_000L)
            null
        })
        assertEquals(8, local.total)
        assertEquals(603, local.items.first().mediaId)
        try {
            MaCollectionArchive.snapshot(8659010, 0) { throw kotlinx.coroutines.CancellationException("stop") }
            fail("Cancellation must propagate")
        } catch (_: kotlinx.coroutines.CancellationException) {
            // Expected.
        }
    }

    @Test fun slowFirstItemDoesNotBlockTheFifthOrChangeOrder() = runTest {
        val page = checkNotNull(MaCollectionArchive.snapshot(8659010, 0) { null })
        val ids = page.items.map { it.mediaId }
        val fifth = kotlinx.coroutines.CompletableDeferred<Unit>()
        var active = 0
        var peak = 0
        val loaded = kotlinx.coroutines.withTimeout(2_000L) {
            MaCollectionArchive.hydrate(page) { item ->
                active++
                peak = maxOf(peak, active)
                if (item.mediaId == ids.first()) fifth.await()
                if (item.mediaId == ids[4]) fifth.complete(Unit)
                kotlinx.coroutines.delay(1L)
                active--
                item.mediaId
            }
        }
        assertEquals(4, peak)
        assertEquals(ids, loaded)
        var calls = 0
        val missing = MaCollectionArchive.hydrate<String>(page) { calls++; null }
        assertNull(missing)
        assertTrue(calls in 1..4)
    }
}
