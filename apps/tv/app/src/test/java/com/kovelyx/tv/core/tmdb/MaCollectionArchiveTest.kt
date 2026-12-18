package com.kovelyx.tv.core.tmdb

import kotlinx.coroutines.test.runTest
import org.junit.Test
import org.junit.Assert.*

class MaCollectionArchiveTest {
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
}
