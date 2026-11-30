package com.kovelyx.app.features.watching.application

import com.kovelyx.app.features.watchprogress.ContinueWatchingItem
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class ManualWatchedItemTest {
    private val movie = ContinueWatchingItem(
        parentMetaId = "tt1234567", parentMetaType = "movie", videoId = "tt1234567",
        title = "Film", subtitle = "", imageUrl = null, resumePositionMs = 600000L,
        durationMs = 7200000L, progressFraction = 1f / 12f,
    )

    @Test fun filmRetainsItsIdentityWithoutEpisodeCoordinates() {
        val mark = movie.toManualWatchedItem()
        assertEquals("tt1234567", mark.id)
        assertEquals("movie", mark.type)
        assertNull(mark.season)
        assertNull(mark.episode)
    }

    @Test fun seriesMarksOnlyTheSelectedEpisode() {
        val mark = movie.copy(parentMetaType = "series", videoId = "tt1234567:2:4",
            seasonNumber = 2, episodeNumber = 4, episodeTitle = "Episode 4").toManualWatchedItem()
        assertEquals("tt1234567:2:4", mark.videoId)
        assertEquals(2, mark.season)
        assertEquals(4, mark.episode)
    }

    @Test fun animePreservesAddonNumbering() {
        val mark = movie.copy(parentMetaType = "anime", videoId = "kitsu:123:7",
            episodeNumber = 7, isNextUp = true).toManualWatchedItem()
        assertEquals("anime", mark.type)
        assertEquals("kitsu:123:7", mark.videoId)
        assertNull(mark.season)
        assertEquals(7, mark.episode)
    }
}
