package com.kovelyx.tv.ui.screens.home

import org.junit.Assert.*
import org.junit.Test

class HeroNavigationTest {
    @Test fun onlyRepeatedMovesInTheSameRowAreRapid() {
        assertFalse(rapidHeroMove(true, 0, 68))
        assertFalse(rapidHeroMove(false, 40, 80))
        assertTrue(rapidHeroMove(true, 40, 40))
        assertTrue(rapidHeroMove(true, 40, 340))
        assertFalse(rapidHeroMove(true, 40, 341))
        assertFalse(rapidHeroMove(true, 80, 40))
    }

    @Test fun prefetchMatchesFirstPaintAndLeavesRevalidationIndependent() {
        val key = posterMemoryKey("cover", 300, 450)
        assertEquals("cover_300x450_v0", key)
        assertEquals(key, posterMemoryKey("cover", 300, 450, 0))
        assertNotEquals(key, posterMemoryKey("cover", 300, 450, 1))
        assertNotEquals(key, posterMemoryKey("cover", 800, 450))
    }

    @Test fun oneNeighbourInTheScrollDirectionWithoutWrapping() {
        assertEquals(6, adjacentPosterIndex(2, 5, 8, false))
        assertEquals(1, adjacentPosterIndex(2, 5, 8, true))
        assertNull(adjacentPosterIndex(0, 3, 8, true))
        assertNull(adjacentPosterIndex(4, 7, 8, false))
        assertNull(adjacentPosterIndex(2, 5, 3, true))
        assertNull(adjacentPosterIndex(-1, -1, 0, false))
    }
}
