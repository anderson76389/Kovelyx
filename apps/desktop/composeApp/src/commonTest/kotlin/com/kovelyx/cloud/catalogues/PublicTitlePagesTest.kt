package com.kovelyx.cloud.catalogues

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlin.test.*

class PublicTitlePagesTest {
    private class Storage(val files: MutableMap<Int, String> = mutableMapOf()) : TitleStorage {
        var writes = 0
        var time = 10_000L
        override fun nowMs() = time
        override suspend fun read(slot: Int) = files[slot]
        override suspend fun replace(slot: Int, json: String) { writes++; files[slot] = json }
    }

    @Test fun onlyCompletePublicPagesSurviveRestartAndExpire() = runTest {
        val store = Storage()
        val titles = checkNotNull(bundledSlice(8659010, 0, 20) { id, type ->
            PublicTitle(id, type, "Titre $id", "/cover.jpg", null, "2024-01-01", 7.0, 99)
        }).items
        val old = PublicTitlePages.storage.value
        try {
            PublicTitlePages.storage.value = store
            PublicTitlePages.save(8659010, 0, "fr", titles.reversed())
            PublicTitlePages.save(8659010, 0, "fr", titles.dropLast(1))
            PublicTitlePages.save(8659010, 0, "fr", titles.map { it.copy(poster = "https://invalid.example/path?key=private") })
            assertTrue(store.files.isEmpty())
            PublicTitlePages.save(8659010, 0, "fr", titles)
            val restarted = Storage(store.files)
            PublicTitlePages.storage.value = restarted
            assertEquals(titles, PublicTitlePages.read(8659010, 0, "fr"))
            assertNull(PublicTitlePages.read(8659010, 20, "fr"))
            assertNull(PublicTitlePages.read(8659010, 0, "en"))
            restarted.time += 48L * 3600000
            assertNull(PublicTitlePages.read(8659010, 0, "fr"))
            restarted.time = 10_000L
            store.files[store.files.keys.single()] = "{"
            assertNull(PublicTitlePages.read(8659010, 0, "fr"))
        } finally {
            PublicTitlePages.storage.value = old
        }
    }

    @Test fun unavailableStorageFallsBackAndCancellationPropagates() = runTest {
        val old = PublicTitlePages.storage.value
        try {
            PublicTitlePages.storage.value = object : TitleStorage {
                override fun nowMs() = 0L
                override suspend fun read(slot: Int): String? = error("offline")
                override suspend fun replace(slot: Int, json: String) = Unit
            }
            assertNull(PublicTitlePages.read(8659010, 0, "fr"))
            PublicTitlePages.storage.value = object : TitleStorage by Storage() {
                override suspend fun read(slot: Int): String? = throw CancellationException()
            }
            assertFailsWith<CancellationException> { PublicTitlePages.read(8659010, 0, "fr") }
        } finally {
            PublicTitlePages.storage.value = old
        }
    }

    @Test fun collidingListsSurviveRestartWithoutRewritingIdenticalPages() = runTest {
        val previous = PublicTitlePages.storage.value
        val disk = Storage()
        try {
            PublicTitlePages.storage.value = disk
            val lists = listOf(8659010, 8659138, 8677442, 8679746).associateWith { listId ->
                checkNotNull(bundledSlice(listId, 0, 20) { id, type ->
                    PublicTitle(id, type, "Titre $id", null, null, null, null, null)
                }).items
            }
            for ((id, titles) in lists) PublicTitlePages.save(id, 0, "fr", titles)
            assertEquals(1, disk.files.size)
            assertEquals(4, disk.writes)
            assertTrue(disk.files.values.single().encodeToByteArray().size <= 65536)
            for ((id, titles) in lists) PublicTitlePages.save(id, 0, "fr", titles)
            assertEquals(4, disk.writes)
            PublicTitlePages.storage.value = Storage(disk.files)
            for ((id, titles) in lists) {
                assertEquals(titles, PublicTitlePages.read(id, 0, "fr"))
                assertNull(PublicTitlePages.read(id, 0, "en"))
            }
            val changed = lists.getValue(8659010).map { it.copy(title = "Nouveau") }
            PublicTitlePages.save(8659010, 0, "fr", changed)
            assertEquals(changed, PublicTitlePages.read(8659010, 0, "fr"))
            assertEquals(lists[8659138], PublicTitlePages.read(8659138, 0, "fr"))
        } finally {
            PublicTitlePages.storage.value = previous
        }
    }
}
