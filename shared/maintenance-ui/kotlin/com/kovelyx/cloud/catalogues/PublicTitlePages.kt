package com.kovelyx.cloud.catalogues

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

// Only these public metadata fields may cross the disk boundary. Never store
// a URL, a request, credentials, profile identifiers or viewing progress.
@Serializable
internal data class PublicTitle(
    val id: Int,
    val type: String,
    val title: String,
    val poster: String?,
    val backdrop: String?,
    val date: String?,
    val rating: Double?,
    val votes: Int?
)

internal interface TitleStorage {
    fun nowMs(): Long
    suspend fun read(slot: Int): String?
    suspend fun replace(slot: Int, json: String)
}

internal object PublicTitlePages {
    private const val TTL = 48L * 60 * 60 * 1000
    private val image = Regex("/[a-zA-Z0-9_-]{1,128}\\.(?:jpg|jpeg|webp|png)")
    private val isoDate = Regex("[0-9]{4}-[0-9]{2}-[0-9]{2}")
    val storage = MutableStateFlow<TitleStorage?>(null)

    @Serializable
    private data class Page(
        val listId: Int, val offset: Int, val language: String, val saved: Long,
        val titles: List<PublicTitle>
    )

    private fun slot(id: Int, offset: Int, language: String) =
        ((id * 31 + offset / 20) * 31 + language.hashCode()) and 127

    data class OfflinePage(val titles: List<PublicTitle>, val hasMore: Boolean)

    // Derive pagination from the same verified slice, never from untrusted disk fields.
    private fun verified(page: Page): OfflinePage? {
        if (page.language.length !in 1..32 || page.offset < 0 || page.offset % 20 != 0 ||
            page.titles.size !in 1..20) return null
        val slice = bundledSlice(page.listId, page.offset, 20) { id, type -> id to type } ?: return null
        if (page.titles.size != slice.items.size) return null
        val valid = page.titles.withIndex().all { (i, title) ->
            slice.items[i] == (title.id to title.type) &&
                title.title.isNotBlank() && title.title.length <= 500 &&
                (title.poster == null || image.matches(title.poster)) &&
                (title.backdrop == null || image.matches(title.backdrop)) &&
                (title.date == null || title.date.isEmpty() || isoDate.matches(title.date)) &&
                (title.rating == null || title.rating in 0.0..10.0) &&
                (title.votes == null || title.votes >= 0)
        }
        return if (valid) OfflinePage(page.titles, slice.next != null) else null
    }

    // Keep the original file names and read old single-page files in place.
    // Colliding public lists share the same 64 KiB budget, newest first.
    private val writers = Array(128) { Mutex() }
    private fun Page.matches(id: Int, start: Int, locale: String) =
        listId == id && offset == start && language == locale

    private suspend fun pages(disk: TitleStorage, index: Int, now: Long): List<Page> {
        val raw = disk.read(index) ?: return emptyList()
        return try {
            val pages = if (raw.startsWith("[")) Json.decodeFromString<List<Page>>(raw)
                else listOf(Json.decodeFromString<Page>(raw))
            pages.take(4).filter { it.saved > 0 && now - it.saved in 0 until TTL &&
                slot(it.listId, it.offset, it.language) == index }
        } catch (_: IllegalArgumentException) {
            emptyList()
        }
    }

    suspend fun save(id: Int, offset: Int, language: String, titles: List<PublicTitle>) {
        val disk = storage.value ?: return
        val index = slot(id, offset, language)
        try {
            writers[index].withLock {
                val now = disk.nowMs()
                val page = Page(id, offset, language, now, titles)
                if (verified(page) == null) return
                val old = pages(disk, index, now)
                val same = old.firstOrNull { it.matches(id, offset, language) }
                if (same != null && now - same.saved < 15 * 60_000L && same.titles == titles) return
                val keep = old.filter { !it.matches(id, offset, language) && verified(it) != null }.take(3)
                for (n in keep.size downTo 0) {
                    val json = if (n == 0) Json.encodeToString(page)
                        else Json.encodeToString(listOf(page) + keep.take(n))
                    if (json.encodeToByteArray().size <= 65536) {
                        disk.replace(index, json)
                        break
                    }
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Cache pressure or a read-only filesystem must never fail a live list.
        }
    }

    suspend fun read(id: Int, offset: Int, language: String): List<PublicTitle>? =
        readPage(id, offset, language)?.titles

    suspend fun readPage(id: Int, offset: Int, language: String): OfflinePage? {
        val disk = storage.value ?: return null
        return try {
            val index = slot(id, offset, language)
            pages(disk, index, disk.nowMs()).firstOrNull { it.matches(id, offset, language) }?.let(::verified)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }
}
