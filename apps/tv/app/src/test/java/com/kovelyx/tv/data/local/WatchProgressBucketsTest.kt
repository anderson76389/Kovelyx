package com.kovelyx.tv.data.local

import com.kovelyx.tv.domain.model.WatchProgress
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WatchProgressBucketsTest {
    @Test
    fun `split keeps only the newest 200 entries in recent`() {
        val entries = (0 until 250).associate { index ->
            "item$index" to progress("item$index", lastWatched = index.toLong())
        }

        val buckets = splitWatchProgressEntries(entries)

        assertEquals(200, buckets.recent.size)
        assertEquals(50, buckets.archive.size)
        assertTrue("item249" in buckets.recent)
        assertTrue("item50" in buckets.recent)
        assertTrue("item49" in buckets.archive)
        assertFalse("item50" in buckets.archive)
    }

    @Test
    fun `merge lets recent entries override archive duplicates`() {
        val archiveItem = progress("item", position = 100L, lastWatched = 1L)
        val recentItem = progress("item", position = 200L, lastWatched = 2L)

        val merged = mergeWatchProgressBuckets(
            recent = mapOf("item" to recentItem),
            archive = mapOf("item" to archiveItem)
        )

        assertEquals(1, merged.size)
        assertEquals(recentItem, merged["item"])
    }

    @Test
    fun `split removes legacy series mirror when episode entries exist`() {
        val mirror = progress("series", lastWatched = 1L)
        val episode = progress(
            contentId = "series",
            season = 1,
            episode = 2,
            lastWatched = 2L
        )

        val buckets = splitWatchProgressEntries(
            mapOf(
                "series" to mirror,
                "series_s1e2" to episode
            )
        )
        val merged = mergeWatchProgressBuckets(buckets.recent, buckets.archive)

        assertFalse("series" in merged)
        assertEquals(episode, merged["series_s1e2"])
    }

    @Test
    fun cloudBatchPreservesConcurrentPlaybackAndIndependentEpisodes() {
        val first = progress("show", season = 1, episode = 1, lastWatched = 10L)
        val second = first.copy(episode = 2, lastWatched = 40L)
        val local = mutableMapOf("show_s1e1" to first, "show_s1e2" to second,
            "poster" to progress("poster", lastWatched = 1L).copy(poster = "art"))
        val before = local.keys.toSet() + "removed"
        val batch = (1..500).associate { "film$it" to progress("film$it", lastWatched = it.toLong()) }
        mergeCloudHistory(local, batch + mapOf(
            "poster" to progress("poster", lastWatched = 20L),
            "removed" to progress("removed", lastWatched = 20L),
            "show_s1e2" to second.copy(lastWatched = 30L)
        ), mapOf("show_s1e1" to 10L, "show_s1e2" to 12L), before)
        assertFalse("show_s1e1" in local)
        assertFalse("removed" in local)
        assertEquals(second, local["show_s1e2"])
        assertEquals("art", local["poster"]?.poster)
        assertEquals(20L, local.getValue("poster").lastWatched)
        assertEquals(502, local.size)
    }

    private fun progress(
        contentId: String,
        position: Long = 1_000L,
        season: Int? = null,
        episode: Int? = null,
        lastWatched: Long
    ) = WatchProgress(
        contentId = contentId,
        contentType = if (season == null) "movie" else "series",
        name = contentId,
        poster = null,
        backdrop = null,
        logo = null,
        videoId = contentId,
        season = season,
        episode = episode,
        episodeTitle = null,
        position = position,
        duration = 10_000L,
        lastWatched = lastWatched
    )
}
