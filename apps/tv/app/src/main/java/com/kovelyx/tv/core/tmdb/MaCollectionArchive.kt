package com.kovelyx.tv.core.tmdb

import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import com.squareup.moshi.Json
import com.squareup.moshi.JsonClass

/** Secours Ma-Collection : liste d'identifiants effectivement archivés au 17/12/2026.
 * Aucun compte, clé TMDB ou profil transmis au Worker. Les titres restent lus via TMDB.
 * Les listes ordinaires et les références non archivées ne sont jamais redirigées.
 */
internal object MaCollectionArchive {
    const val BASE = "https://ma-collection.mailpromahe.workers.dev"
    const val PAGE_SIZE = 20
    private val knownIds = setOf(
        8659010, 8659011, 8659012, 8659013, 8659014, 8659015, 8659016, 8659017, 8659018,
        8659019, 8659020, 8659021, 8659022, 8659023, 8659024, 8659025, 8659026, 8659028,
        8659029, 8659030, 8659031, 8659032, 8659033, 8659034, 8659035, 8659036, 8659037,
        8659038, 8659039, 8659040, 8659041, 8659042, 8659043, 8659044, 8659045, 8659046,
        8659047, 8659048, 8659049, 8659050, 8659051, 8659052, 8659053, 8659054, 8659055,
        8659056, 8659057, 8659058, 8659059, 8659060, 8659061, 8659062, 8659063, 8659064,
        8659065, 8659066, 8659067, 8659068, 8659069, 8659070, 8659071, 8659072, 8659073,
        8659074, 8659075, 8659076, 8659077, 8659078, 8659079, 8659080, 8659081, 8659082,
        8659083, 8659084, 8659085, 8659086, 8659088, 8659089, 8659090, 8659091, 8659092,
        8659093, 8659094, 8659095, 8659096, 8659097, 8659098, 8659099, 8659100, 8659101,
        8659102, 8659103, 8659104, 8659105, 8659106, 8659107, 8659108, 8659109, 8659110,
        8659111, 8659112, 8659113, 8659114, 8659115, 8659116, 8659117, 8659118, 8659119,
        8659120, 8659121, 8659122, 8659123, 8659124, 8659125, 8659128, 8659130, 8659131,
        8659132, 8659133, 8659134, 8659135, 8659136, 8659137, 8659138, 8659140, 8659141,
        8659142, 8659143, 8659144, 8659145, 8659146, 8659147, 8659148, 8659149, 8659150,
        8659151, 8659152, 8659154, 8659155, 8659156, 8659157, 8659158, 8659159, 8659160,
        8659161, 8659162, 8660201, 8677426, 8677427, 8677428, 8677429, 8677430, 8677431,
        8677432, 8677433, 8677434, 8677435, 8677436, 8677437, 8677438, 8677439, 8677440,
        8677441, 8677442, 8677443, 8677444, 8677445, 8677446, 8677447, 8677448, 8677449,
        8677450, 8677451, 8677452, 8677453, 8677454, 8677455, 8677456, 8677457, 8677458,
        8677459, 8677460, 8677461, 8677462, 8679739, 8679740, 8679741, 8679742, 8679743,
        8679744, 8679745, 8679746, 8679747, 8679748, 8679749, 8679750, 8679751, 8679752,
        8679753, 8679754, 8679755, 8687275, 8687276, 8687277, 8687278, 8687279, 8687280,
        8687281, 8687282, 8690641, 8690642, 8690643, 8690644, 8690645, 8690646, 8690647,
        8690648, 8690649, 8690650, 8690651, 8690652, 8690653, 8690654, 8690656, 8690657,
        8690658, 8690659, 8690660, 8690661, 8690662, 8690663, 8690664, 8690665, 8690666,
        8690667, 8690668, 8690669, 8690670, 8690671, 8690672, 8690673, 8690674, 8690675,
        8690676, 8690677, 8690678, 8690679, 8690680, 8690681, 8690682, 8690683, 8690684,
        8690685, 8690686, 8690687, 8690691, 8690692, 8690693, 8690694, 8690695, 8690696, 8690697,
    )
    // Une page suivante vide marque la fin de la liste, jamais un retour au début.
    fun tryEmptyPage(id: Int, page: Int): Boolean = page == 1 && id in knownIds

    fun offset(id: Int, page: Int): Int? =
        if (id in knownIds && page in 1..50001) (page - 1) * PAGE_SIZE else null

    fun validate(id: Int, offset: Int, snapshot: MaCollectionArchivePage): Boolean {
        if (snapshot.schema != 1 || snapshot.listId != id || snapshot.offset != offset ||
            snapshot.limit != PAGE_SIZE || !snapshot.originalOrderPreserved || snapshot.total < 0 ||
            !snapshot.sourceSha256.matches(Regex("[0-9a-f]{64}"))) return false
        val expected = (snapshot.total - offset).coerceIn(0, PAGE_SIZE)
        val next = if (offset + expected < snapshot.total) offset + expected else null
        return snapshot.items.size == expected && snapshot.nextOffset == next &&
            snapshot.items.all { it.mediaId > 0 && it.mediaType in setOf("movie", "tv") } &&
            snapshot.items.distinctBy { it.mediaType to it.mediaId }.size == snapshot.items.size
    }

    // Groupes bornés de quatre détails TMDB à la fois, sans faire disparaître
    // silencieusement les éléments manquants d'une page archivée.
    suspend fun <T : Any> hydrate(
        snapshot: MaCollectionArchivePage,
        load: suspend (MaCollectionArchiveItem) -> T?,
    ): List<T>? = kotlinx.coroutines.coroutineScope {
        val result = mutableListOf<T>()
        for (batch in snapshot.items.chunked(4)) {
            val values = batch.map { item -> async { load(item) } }.awaitAll()
            if (values.any { it == null }) return@coroutineScope null
            result.addAll(values.filterNotNull())
        }
        result
    }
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
