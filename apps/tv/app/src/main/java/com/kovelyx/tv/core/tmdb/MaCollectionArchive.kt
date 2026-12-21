package com.kovelyx.tv.core.tmdb

import com.kovelyx.cloud.catalogues.PublicTitlePages
import com.kovelyx.cloud.catalogues.bundledSlice
import com.kovelyx.cloud.catalogues.bundledTmdbRow
import com.kovelyx.cloud.catalogues.hydrateInOrder
import com.kovelyx.cloud.catalogues.preferRemoteArchive
import com.squareup.moshi.Json
import com.squareup.moshi.JsonClass

/** Secours Ma-Collection : listes publiques intégrées lors de la compilation.
 * Aucun compte, clé TMDB ou profil transmis au Worker. Les titres restent lus via TMDB.
 * Les listes ordinaires et les références non archivées ne sont jamais redirigées.
 */
internal object MaCollectionArchive {
    const val BASE = "https://ma-collection.mailpromahe.workers.dev"
    const val PAGE_SIZE = 20
    private val digestPattern = Regex("[0-9a-f]{64}")

    suspend fun offlinePage(id: Int, page: Int, language: String): PublicTitlePages.OfflinePage? {
        val start = offset(id, page) ?: return null
        return PublicTitlePages.readPage(id, start, language)
    }

    suspend fun snapshot(
        id: Int, offset: Int, remote: suspend () -> MaCollectionArchivePage?,
    ): MaCollectionArchivePage? {
        if (offset !in 0..1_000_000 || offset % PAGE_SIZE != 0 || bundledTmdbRow(id) == null) return null
        return preferRemoteArchive(remote, { validate(id, offset, it) }) {
            bundledSlice(id, offset, PAGE_SIZE, ::MaCollectionArchiveItem)?.let { slice ->
                MaCollectionArchivePage(
                    1, id, slice.digest, true, slice.total, offset, PAGE_SIZE, slice.next, slice.items,
                )
            }
        }
    }

    // Une page suivante vide marque la fin de la liste, jamais un retour au début.
    fun tryEmptyPage(id: Int, page: Int): Boolean = page == 1 && bundledTmdbRow(id) != null

    fun offset(id: Int, page: Int): Int? =
        if (bundledTmdbRow(id) != null && page in 1..50001) (page - 1) * PAGE_SIZE else null

    fun validate(id: Int, offset: Int, snapshot: MaCollectionArchivePage): Boolean {
        if (snapshot.schema != 1 || snapshot.listId != id || snapshot.offset != offset ||
            snapshot.limit != PAGE_SIZE || !snapshot.originalOrderPreserved || snapshot.total < 0 ||
            !snapshot.sourceSha256.matches(digestPattern)) return false
        val expected = (snapshot.total - offset).coerceIn(0, PAGE_SIZE)
        val next = if (offset + expected < snapshot.total) offset + expected else null
        return snapshot.items.size == expected && snapshot.nextOffset == next &&
            snapshot.items.all { it.mediaId > 0 && (it.mediaType == "movie" || it.mediaType == "tv") } &&
            snapshot.items.distinctBy { it.mediaType to it.mediaId }.size == snapshot.items.size
    }

    suspend fun <T : Any> hydrate(
        snapshot: MaCollectionArchivePage,
        load: suspend (MaCollectionArchiveItem) -> T?,
    ): List<T>? = hydrateInOrder(snapshot.items, load)
}

@JsonClass(generateAdapter = true)
data class MaCollectionArchivePage(
    val schema: Int,
    @Json(name = "list_id") val listId: Int,
    @Json(name = "source_sha256") val sourceSha256: String,
    @Json(name = "original_order_preserved") val originalOrderPreserved: Boolean,
    val total: Int,
    val offset: Int,
    val limit: Int,
    @Json(name = "next_offset") val nextOffset: Int? = null,
    val items: List<MaCollectionArchiveItem>,
)

@JsonClass(generateAdapter = true)
data class MaCollectionArchiveItem(
    @Json(name = "media_id") val mediaId: Int,
    @Json(name = "media_type") val mediaType: String,
)
