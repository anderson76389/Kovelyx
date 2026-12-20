package com.kovelyx.tv.core.tmdb

import android.content.Context
import com.kovelyx.tv.core.network.NetworkResult
import com.kovelyx.tv.core.sync.CloudflareTvCatalogueAccess
import com.kovelyx.tv.data.local.TmdbSettingsDataStore
import com.kovelyx.tv.data.remote.api.TmdbApi
import com.kovelyx.tv.data.remote.api.TmdbDiscoverResponse
import com.kovelyx.tv.data.remote.api.TmdbDiscoverResult
import com.kovelyx.tv.data.remote.api.TmdbCollectionResponse
import com.kovelyx.tv.data.remote.api.TmdbCompanyDetailsResponse
import com.kovelyx.tv.data.remote.api.TmdbListDetailsResponse
import com.kovelyx.tv.data.remote.api.TmdbListItem
import com.kovelyx.tv.data.remote.api.TmdbNetworkDetailsResponse
import com.kovelyx.tv.domain.model.TmdbCollectionFilters
import com.kovelyx.tv.domain.model.TmdbCollectionMediaType
import com.kovelyx.tv.domain.model.TmdbCollectionSource
import com.kovelyx.tv.domain.model.TmdbCollectionSourceType
import com.kovelyx.tv.domain.model.TmdbSettings
import io.mockk.coEvery
import io.mockk.every
import io.mockk.mockk
import io.mockk.mockkObject
import io.mockk.unmockkObject
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertFalse
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.Before
import org.junit.After
import retrofit2.Response
import retrofit2.http.Query

class TmdbCollectionSourceResolverTest {
    // Exercise the real resolver with a synthetic shared key, not a CI secret.
    private val sharedCatalogueKey = "a".repeat(32)

    @Before
    fun setUpCatalogueAccess() {
        mockkObject(CloudflareTvCatalogueAccess)
        every { CloudflareTvCatalogueAccess.tmdbKey() } returns sharedCatalogueKey
    }

    @After
    fun tearDownCatalogueAccess() {
        unmockkObject(CloudflareTvCatalogueAccess)
    }

    private val context = mockk<Context>(relaxed = true)
    private val settings = mockk<TmdbSettingsDataStore> {
        every { this@mockk.settings } returns MutableStateFlow(TmdbSettings(language = "en"))
    }

    @Test
    fun `parseTmdbId accepts ids and tmdb urls`() {
        val resolver = TmdbCollectionSourceResolver(context, mockk(relaxed = true), settings)

        assertEquals(123, resolver.parseTmdbId("123"))
        assertEquals(456, resolver.parseTmdbId("https://www.themoviedb.org/list/456-marvel"))
        assertEquals(789, resolver.parseTmdbId("https://www.themoviedb.org/collection/789"))
    }

    @Test
    fun `movie discover uses primary release date query params`() {
        val queryNames = TmdbApi::class.java.methods
            .first { it.name == "discoverMovies" }
            .parameterAnnotations
            .flatMap { annotations -> annotations.mapNotNull { it as? Query } }
            .map { it.value }

        assertTrue("primary_release_date.gte" in queryNames)
        assertTrue("primary_release_date.lte" in queryNames)
        assertFalse("release_date.gte" in queryNames)
        assertFalse("release_date.lte" in queryNames)
        assertTrue("without_companies" in queryNames)
        assertTrue("without_genres" in queryNames)
        assertTrue("without_keywords" in queryNames)
        assertTrue("without_watch_providers" in queryNames)
    }

    @Test
    fun `list source maps items and pagination`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getListDetails(44, sharedCatalogueKey, "en", 2) } returns Response.success(
            TmdbListDetailsResponse(
                id = 44,
                name = "A List",
                items = listOf(
                    TmdbListItem(
                        id = 10,
                        title = "Movie",
                        mediaType = "movie",
                        posterPath = "/poster.jpg",
                        releaseDate = "2024-01-01",
                        voteAverage = 7.5
                    ),
                    TmdbListItem(
                        id = 11,
                        name = "Show",
                        mediaType = "tv",
                        posterPath = "/show.jpg",
                        firstAirDate = "2023-02-03",
                        voteAverage = 8.0
                    )
                ),
                page = 2,
                totalPages = 3
            )
        )
        val resolver = TmdbCollectionSourceResolver(context, api, settings)
        val result = resolver.resolve(
            TmdbCollectionSource(
                sourceType = TmdbCollectionSourceType.LIST,
                title = "Imported",
                tmdbId = 44
            ),
            page = 2
        ).first { it is NetworkResult.Success } as NetworkResult.Success

        assertEquals("Imported", result.data.catalogName)
        assertEquals(2, result.data.items.size)
        assertEquals("tmdb:10", result.data.items[0].id)
        assertEquals("series", result.data.items[1].apiType)
        assertEquals(2, result.data.currentPage)
        assertTrue(result.data.hasMore)
    }

    @Test
    fun `list import metadata uses tmdb list name`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getListDetails(44, any(), "en", 1) } returns Response.success(
            TmdbListDetailsResponse(
                id = 44,
                name = "Weekend Watchlist"
            )
        )
        val resolver = TmdbCollectionSourceResolver(context, api, settings)

        val metadata = resolver.listImportMetadata(44)

        assertEquals("Weekend Watchlist", metadata.title)
    }

    @Test
    fun `collection import metadata uses name and poster cover`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getCollectionDetails(10, any(), "en") } returns Response.success(
            TmdbCollectionResponse(
                id = 10,
                name = "Star Wars Collection",
                posterPath = "/collection.jpg",
                backdropPath = "/collection-backdrop.jpg"
            )
        )
        val resolver = TmdbCollectionSourceResolver(context, api, settings)

        val metadata = resolver.collectionImportMetadata(10)

        assertEquals("Star Wars Collection", metadata.title)
        assertEquals("https://image.tmdb.org/t/p/w500/collection.jpg", metadata.coverImageUrl)
    }

    @Test
    fun `company import metadata uses name and logo cover`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getCompanyDetails(420, any()) } returns Response.success(
            TmdbCompanyDetailsResponse(
                id = 420,
                name = "Marvel Studios",
                logoPath = "/marvel.png"
            )
        )
        val resolver = TmdbCollectionSourceResolver(context, api, settings)

        val metadata = resolver.companyImportMetadata(420)

        assertEquals("Marvel Studios", metadata.title)
        assertEquals("https://image.tmdb.org/t/p/w500/marvel.png", metadata.coverImageUrl)
    }

    @Test
    fun `network import metadata uses name and logo cover`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getNetworkDetails(2552, any()) } returns Response.success(
            TmdbNetworkDetailsResponse(
                id = 2552,
                name = "Apple TV+",
                logoPath = "/apple.png"
            )
        )
        val resolver = TmdbCollectionSourceResolver(context, api, settings)

        val metadata = resolver.networkImportMetadata(2552)

        assertEquals("Apple TV+", metadata.title)
        assertEquals("https://image.tmdb.org/t/p/w500/apple.png", metadata.coverImageUrl)
    }

    @Test
    fun `discover source forwards advanced movie filters`() = runTest {
        val api = mockk<TmdbApi>()
        var capturedGenres: String? = null
        var capturedDateGte: String? = null
        var capturedRating: Double? = null
        var capturedKeywords: String? = null
        var capturedCompanies: String? = null
        var capturedWithoutCompanies: String? = null
        var capturedWithoutGenres: String? = null
        var capturedWithoutKeywords: String? = null
        var capturedWithoutWatchProviders: String? = null
        coEvery {
            api.discoverMovies(
                any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any(), any()
            )
        } answers {
            capturedCompanies = arg(4)
            capturedGenres = arg(7)
            capturedDateGte = arg(8)
            capturedRating = arg(9)
            capturedKeywords = arg(13)
            capturedWithoutCompanies = arg(18)
            capturedWithoutGenres = arg(19)
            capturedWithoutKeywords = arg(20)
            capturedWithoutWatchProviders = arg(21)
            Response.success(
                TmdbDiscoverResponse(
                    page = 1,
                    totalPages = 1,
                    results = listOf(
                        TmdbDiscoverResult(
                            id = 99,
                            title = "Filtered",
                            posterPath = "/filtered.jpg",
                            releaseDate = "2020-01-01"
                        )
                    )
                )
            )
        }
        val resolver = TmdbCollectionSourceResolver(context, api, settings)
        val result = resolver.resolve(
            TmdbCollectionSource(
                sourceType = TmdbCollectionSourceType.DISCOVER,
                title = "Filtered",
                mediaType = TmdbCollectionMediaType.MOVIE,
                filters = TmdbCollectionFilters(
                    withGenres = "28,12",
                    releaseDateGte = "2020-01-01",
                    voteAverageGte = 7.0,
                    withKeywords = "9715",
                    withCompanies = "420",
                    withoutCompanies = "2",
                    withoutGenres = "16",
                    withoutKeywords = "818",
                    withoutWatchProviders = "8|337"
                )
            )
        ).first { it is NetworkResult.Success } as NetworkResult.Success

        assertEquals("28,12", capturedGenres)
        assertEquals("2020-01-01", capturedDateGte)
        assertEquals(7.0, capturedRating)
        assertEquals("9715", capturedKeywords)
        assertEquals("420", capturedCompanies)
        assertEquals("2", capturedWithoutCompanies)
        assertEquals("16", capturedWithoutGenres)
        assertEquals("818", capturedWithoutKeywords)
        assertEquals("8|337", capturedWithoutWatchProviders)
        assertEquals("tmdb:99", result.data.items.single().id)
    }

    @Test
    fun `missing archived list resolves real movie and series IDs with no archive credential`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getListDetails(8659010, any(), "en", 1) } returns
            Response.error(404, okhttp3.ResponseBody.create(null, "{}"))
        coEvery { api.getMaCollectionArchive(8659010, 0, 20) } returns Response.success(
            MaCollectionArchivePage(1, 8659010, "a".repeat(64), true, 2, 0, 20, null,
                listOf(MaCollectionArchiveItem(21, "tv"), MaCollectionArchiveItem(7, "movie")))
        )
        coEvery { api.getTvDetails(21, any(), "en") } returns Response.success(
            com.kovelyx.tv.data.remote.api.TmdbDetailsResponse(id = 21, name = "Archived show")
        )
        coEvery { api.getMovieDetails(7, any(), "en") } returns Response.success(
            com.kovelyx.tv.data.remote.api.TmdbDetailsResponse(id = 7, title = "Archived movie")
        )
        val resolver = TmdbCollectionSourceResolver(context, api, settings)
        val result = resolver.resolve(TmdbCollectionSource(
            sourceType = TmdbCollectionSourceType.LIST, title = "Archive", tmdbId = 8659010,
            sortBy = "original"
        )).first { it !is NetworkResult.Loading }
        assertTrue(result is NetworkResult.Success)
        val row = (result as NetworkResult.Success).data
        assertEquals(listOf("tmdb:21", "tmdb:7"), row.items.map { it.id })
        assertEquals(listOf("series", "movie"), row.items.map { it.apiType })
        assertFalse(row.hasMore)
    }

    @Test
    fun `missing list and unreachable archive use the eight known local titles`() = runTest {
        val api = mockk<TmdbApi>()
        coEvery { api.getListDetails(8690687, any(), "en", 1) } returns
            Response.error(404, okhttp3.ResponseBody.create(null, "{}"))
        coEvery { api.getMaCollectionArchive(8690687, 0, 20) } throws java.io.IOException("offline")
        val ids = listOf(603, 9303, 604, 83542, 605, 7459, 624860, 76757)
        ids.forEach { id ->
            coEvery { api.getMovieDetails(id, any(), "en") } returns Response.success(
                com.kovelyx.tv.data.remote.api.TmdbDetailsResponse(id = id, title = "Movie $id")
            )
        }
        val result = TmdbCollectionSourceResolver(context, api, settings).resolve(TmdbCollectionSource(
            sourceType = TmdbCollectionSourceType.LIST, title = "Archive", tmdbId = 8690687,
            sortBy = "original"
        )).first { it !is NetworkResult.Loading }
        assertTrue(result is NetworkResult.Success)
        val row = (result as NetworkResult.Success).data
        assertEquals(ids.map { "tmdb:$it" }, row.items.map { it.id })
        assertFalse(row.hasMore)
    }
}
