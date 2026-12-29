package com.kovelyx.tv.core.tmdb

import android.content.Context
import com.kovelyx.tv.core.network.NetworkResult
import com.kovelyx.tv.core.profile.ProfileManager
import com.kovelyx.tv.core.sync.CloudflareTvCatalogueAccess
import com.kovelyx.tv.data.local.CollectionsDataStore
import com.kovelyx.tv.data.local.ProfileDataStoreFactory
import com.kovelyx.tv.data.local.TmdbSettingsDataStore
import com.kovelyx.tv.data.remote.api.TmdbApi
import com.kovelyx.tv.domain.model.TmdbCollectionMediaType
import com.kovelyx.tv.domain.model.TmdbCollectionSource
import com.kovelyx.tv.domain.model.TmdbCollectionSourceType
import com.kovelyx.tv.domain.model.TmdbSettings
import com.kovelyx.tv.domain.model.TraktCollectionSource
import com.squareup.moshi.Moshi
import com.squareup.moshi.kotlin.reflect.KotlinJsonAdapterFactory
import io.mockk.every
import io.mockk.mockk
import io.mockk.mockkObject
import io.mockk.unmockkObject
import java.io.File
import java.util.Base64
import java.util.zip.GZIPInputStream
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runTest
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import retrofit2.Retrofit
import retrofit2.converter.moshi.MoshiConverterFactory

/** Every Discover and studio row of the public Ma-Collection export, down to the real request URL. */
class MaCollectionRequestsTest {
    private val context = mockk<Context>(relaxed = true)

    @Before
    fun shareSyntheticKey() {
        mockkObject(CloudflareTvCatalogueAccess)
        every { CloudflareTvCatalogueAccess.tmdbKey() } returns "a".repeat(32)
    }

    @After
    fun restore() = unmockkObject(CloudflareTvCatalogueAccess)

    private fun publicExport(): String {
        val fixture = generateSequence(File(System.getProperty("user.dir")!!)) { it.parentFile }
            .map { File(it, "tests/fixtures/ma-collection-complete.json.gz.b64") }.first { it.isFile }
        return GZIPInputStream(Base64.getMimeDecoder().decode(fixture.readText()).inputStream())
            .use { it.readBytes().decodeToString() }
    }

    @Test
    fun `every public row survives import and sends a request TMDB accepts`() = runTest {
        val store = CollectionsDataStore(
            appContext = context,
            factory = mockk<ProfileDataStoreFactory>(relaxed = true),
            profileManager = mockk<ProfileManager>(relaxed = true)
        )
        val folders = store.importFromJson(publicExport()).flatMap { it.folders }
        val sources = folders.flatMap { it.sources }
        assertEquals(756, folders.size)
        assertEquals(3648, sources.size)
        assertEquals(364, sources.count { it is TraktCollectionSource })

        val urls = mutableListOf<HttpUrl>()
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            urls += chain.request().url
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200).message("OK")
                .body("""{"page":1,"total_pages":1,"results":[{"id":1,"title":"A","name":"A"}]}"""
                    .toResponseBody("application/json".toMediaType()))
                .build()
        }.build()
        val api = Retrofit.Builder().baseUrl("https://tmdb.invalid/3/").client(client)
            .addConverterFactory(MoshiConverterFactory.create(Moshi.Builder().add(KotlinJsonAdapterFactory()).build()))
            .build().create(TmdbApi::class.java)
        val settings = mockk<TmdbSettingsDataStore> {
            every { this@mockk.settings } returns MutableStateFlow(TmdbSettings(language = "fr"))
        }
        val resolver = TmdbCollectionSourceResolver(context, api, settings)

        val discover = sources.filterIsInstance<TmdbCollectionSource>().filter {
            it.sourceType == TmdbCollectionSourceType.DISCOVER || it.sourceType == TmdbCollectionSourceType.COMPANY
        }.distinct()
        assertTrue(discover.any { it.sourceType == TmdbCollectionSourceType.COMPANY && it.sortBy == "original" })
        for (source in discover) {
            urls.clear()
            val result = resolver.resolve(source).first { it !is NetworkResult.Loading }
            assertTrue("${source.title}: $result", result is NetworkResult.Success)
            val url = urls.single()
            val tv = source.mediaType == TmdbCollectionMediaType.TV
            val date = if (tv) "first_air_date" else "primary_release_date"
            assertTrue(
                "${source.title}: ${url.queryParameter("sort_by")}",
                url.queryParameter("sort_by") in
                    setOf("popularity.desc", "vote_average.desc", "vote_count.desc", "$date.desc")
            )
            val filters = source.filters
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
                "with_networks" to filters.withNetworks.takeIf { tv },
                "with_companies" to if (source.sourceType == TmdbCollectionSourceType.COMPANY) {
                    source.tmdbId?.toString()
                } else filters.withCompanies
            )
            for ((name, value) in expected) {
                assertEquals("${source.title}: $name", value?.takeIf { it.isNotBlank() }, url.queryParameter(name))
            }
        }
    }
}
