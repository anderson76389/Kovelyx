package com.kovelyx.app.features.collection

import java.io.File
import java.util.Base64
import java.util.zip.GZIPInputStream
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.Json

/** Every row of the public Ma-Collection export, down to the TMDB request parameters. */
class MaCollectionRequestsTest {
    private val json = Json { ignoreUnknownKeys = true }

    private fun publicExport(): String {
        val fixture = generateSequence(File(System.getProperty("user.dir"))) { it.parentFile }
            .map { File(it, "tests/fixtures/ma-collection-complete.json.gz.b64") }.first { it.isFile }
        return GZIPInputStream(Base64.getMimeDecoder().decode(fixture.readText()).inputStream())
            .use { it.readBytes().decodeToString() }
    }

    @Test
    fun everyPublicRowSurvivesImportAndSendsARequestTmdbAccepts() {
        val folders = json.decodeFromString<List<Collection>>(publicExport()).flatMap { it.folders }
        val sources = folders.flatMap { it.resolvedSources }
        assertEquals(756, folders.size)
        assertEquals(3648, sources.size)
        assertEquals(364, sources.count { it.isTrakt && it.traktListId != null })
        assertEquals(13, sources.count { it.addonCatalogSource() != null })

        val tmdb = sources.filter { it.isTmdb }
        assertEquals(3271, tmdb.size)
        val discover = tmdb.filter { it.tmdbSourceType == "DISCOVER" || it.tmdbSourceType == "COMPANY" }.distinct()
        assertTrue(discover.any { it.tmdbSourceType == "COMPANY" && it.sortBy == "original" })
        for (source in tmdb - discover.toSet()) assertNotNull(source.tmdbId, source.title)
        for (source in discover) {
            val type = TmdbCollectionSourceType.valueOf(source.tmdbSourceType!!)
            val media = TmdbCollectionMediaType.fromString(source.mediaType)
            val tv = media == TmdbCollectionMediaType.TV
            val filters = source.filters ?: TmdbCollectionFilters()
            val query = TmdbCollectionSourceResolver.buildDiscoverQuery(source, type, media, "fr-FR", 1, filters)
            val date = if (tv) "first_air_date" else "primary_release_date"
            assertTrue(
                query["sort_by"] in setOf("popularity.desc", "vote_average.desc", "vote_count.desc", "$date.desc"),
                "${source.title}: ${query["sort_by"]}",
            )
            val expected = mapOf(
                "with_genres" to filters.withGenres,
                "without_genres" to filters.withoutGenres,
                "with_keywords" to filters.withKeywords,
                "without_keywords" to filters.withoutKeywords,
                "with_original_language" to filters.withOriginalLanguage,
                "with_origin_country" to filters.withOriginCountry,
                "with_watch_providers" to filters.withWatchProviders,
                "watch_region" to filters.watchRegion,
                "vote_count.gte" to filters.voteCountGte?.toString(),
                "vote_average.gte" to filters.voteAverageGte?.toString(),
                "$date.gte" to filters.releaseDateGte,
                "$date.lte" to filters.releaseDateLte,
                (if (tv) "first_air_date_year" else "year") to filters.year?.toString(),
                "with_networks" to filters.withNetworks,
                "with_companies" to if (type == TmdbCollectionSourceType.COMPANY) {
                    source.tmdbId?.toString()
                } else filters.withCompanies,
            )
            for ((name, value) in expected) {
                assertEquals(value?.takeIf { it.isNotBlank() }, query[name], "${source.title}: $name")
            }
        }
    }
}
