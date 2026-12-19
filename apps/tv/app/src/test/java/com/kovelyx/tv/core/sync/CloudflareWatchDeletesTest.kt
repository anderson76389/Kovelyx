package com.kovelyx.tv.core.sync

import com.kovelyx.tv.domain.model.WatchedMutationKey
import com.kovelyx.tv.domain.model.WatchedItem
import io.mockk.coEvery
import io.mockk.coVerify
import io.mockk.mockk
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CloudflareWatchDeletesTest {
    @Test
    fun overlappingShowAndEpisodeRemovalsWriteOnceAndKeepLocalReplay() = runTest {
        val store = mockk<WatchStateMutationStore>(relaxed = true)
        val show = WatchedMutationKey("show", null, null)
        val first = WatchedMutationKey("show", 1, 1)
        val second = WatchedMutationKey("show", 1, 2)
        coEvery { store.progressDeleteTimes(1) } returns emptyMap()
        coEvery { store.watchedDeleteTimes(1) } returns mapOf(show to 100L, first to 110L)
        coEvery { store.pendingWatchedUpserts(1) } returns mapOf(
            second to WatchedItem("show", "series", "Série", 1, 2, 120L))
        val calls = mutableListOf<String>()
        val result = flushCloudflareWatchDeletes(1, store, emptyMap(),
            listOf(CloudflareDeleteRow("a", 3, false, "show", 1, 1, 90L),
                   CloudflareDeleteRow("b", 4, false, "show", 1, 2, 80L),
                   CloudflareDeleteRow("c", 1, false, "show", 1, 3, 115L))) { _, key, _ -> calls += key }
        assertEquals(listOf("a"), calls)
        assertEquals(setOf("a"), result.watched)
    }

    @Test
    fun newerPlaybackAndRewatchedEpisodeSurviveOfflineDeletion() = runTest {
        val store = mockk<WatchStateMutationStore>(relaxed = true)
        val show = WatchedMutationKey("show", null, null)
        coEvery { store.progressDeleteTimes(1) } returns mapOf("film" to 100L)
        coEvery { store.watchedDeleteTimes(1) } returns mapOf(show to 100L)
        coEvery { store.pendingWatchedUpserts(1) } returns emptyMap()
        val calls = mutableListOf<String>()
        val result = flushCloudflareWatchDeletes(1, store,
            mapOf("film" to CloudflareDeleteRow("film", 4, false, activityAt = 101L)),
            listOf(CloudflareDeleteRow("a", 3, false, "show", 1, 1, 100L),
                   CloudflareDeleteRow("b", 4, false, "show", 1, 2, 101L))) { _, key, _ -> calls += key }
        assertEquals(listOf("a"), calls)
        assertTrue(result.progress.isEmpty())
        assertEquals(setOf("a"), result.watched)
    }

    @Test
    fun `deletes use current cloud revisions and are acknowledged only after success`() = runTest {
        val store = mockk<WatchStateMutationStore>(relaxed = true)
        val pending = WatchedMutationKey("show", 1, 2)
        coEvery { store.progressDeleteTimes(4) } returns mapOf("show_s1e2" to 0L)
        coEvery { store.watchedDeleteTimes(4) } returns mapOf(pending to 0L)
        coEvery { store.pendingWatchedUpserts(4) } returns emptyMap()
        val calls = mutableListOf<Triple<String, String, Int>>()
        val result = flushCloudflareWatchDeletes(4, store,
            mapOf("show_s1e2" to CloudflareDeleteRow("show_s1e2", 7, false)),
            listOf(CloudflareDeleteRow("series:show:1:2", 3, false, "show", 1, 2),
                   CloudflareDeleteRow("series:show:1:3", 8, false, "show", 1, 3))) { cat, key, rev ->
            calls += Triple(cat, key, rev)
        }
        assertEquals(listOf(Triple("watch_progress", "show_s1e2", 7),
                            Triple("watched_items", "series:show:1:2", 3)), calls)
        assertEquals(setOf("show_s1e2"), result.progress)
        assertEquals(setOf("series:show:1:2"), result.watched)
        coVerify { store.acknowledgeProgressDeletes(mapOf("show_s1e2" to 0L), 4) }
        coVerify { store.acknowledgeWatchedDeletes(mapOf(pending to 0L), 4) }
        coVerify(exactly = 0) { store.progressDeleteTimes(1) }
    }

    @Test
    fun `offline or conflict keeps the failed deletion pending for another pull`() = runTest {
        val store = mockk<WatchStateMutationStore>(relaxed = true)
        coEvery { store.progressDeleteTimes(2) } returns mapOf("movie" to 0L)
        val failure = runCatching {
            flushCloudflareWatchDeletes(2, store, emptyMap(), emptyList()) { _, _, _ ->
                error("HTTP 409 or offline")
            }
        }
        assertTrue(failure.isFailure)
        coVerify(exactly = 0) { store.acknowledgeProgressDeletes(any(), any()) }
    }

    @Test
    fun `already deleted rows need no duplicate write and whole-show removal covers its episodes`() = runTest {
        val store = mockk<WatchStateMutationStore>(relaxed = true)
        coEvery { store.progressDeleteTimes(1) } returns mapOf("movie" to 0L)
        coEvery { store.watchedDeleteTimes(1) } returns mapOf(WatchedMutationKey("show", null, null) to 0L)
        coEvery { store.pendingWatchedUpserts(1) } returns emptyMap()
        val calls = mutableListOf<String>()
        flushCloudflareWatchDeletes(1, store,
            mapOf("movie" to CloudflareDeleteRow("movie", 4, true)),
            listOf(CloudflareDeleteRow("series:show:1:1", 2, false, "show", 1, 1),
                   CloudflareDeleteRow("series:other:1:1", 2, false, "other", 1, 1),
                   CloudflareDeleteRow("series:show:1:2", 9, true, "show", 1, 2))) { _, key, _ ->
            calls += key
        }
        assertEquals(listOf("series:show:1:1"), calls)
    }
}
