package com.kovelyx.tv.core.tmdb

import com.kovelyx.cloud.catalogues.PublicTitle
import com.kovelyx.cloud.catalogues.PublicTitlePages
import android.content.Context
import android.net.ConnectivityManager
import com.kovelyx.tv.BuildConfig
import com.kovelyx.tv.R
import com.kovelyx.tv.core.network.NetworkResult
import com.kovelyx.tv.data.local.TmdbSettingsDataStore
import com.kovelyx.tv.data.remote.api.TmdbApi
import com.kovelyx.tv.data.remote.api.TmdbCollectionSearchResult
import com.kovelyx.tv.data.remote.api.TmdbCompanySearchResult
import com.kovelyx.tv.data.remote.api.TmdbDiscoverResult
import com.kovelyx.tv.data.remote.api.TmdbListItem
import com.kovelyx.tv.data.remote.api.TmdbPersonCreditCast
import com.kovelyx.tv.data.remote.api.TmdbPersonCreditCrew
import com.kovelyx.tv.domain.model.CatalogRow
import com.kovelyx.tv.domain.model.ContentType
import com.kovelyx.tv.domain.model.MetaPreview
import com.kovelyx.tv.domain.model.PosterShape
import com.kovelyx.tv.domain.model.TmdbCollectionMediaType
import com.kovelyx.tv.domain.model.TmdbCollectionSort
import com.kovelyx.tv.domain.model.TmdbCollectionSource
import com.kovelyx.tv.domain.model.TmdbCollectionSourceType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext
import java.time.LocalDate
import java.util.Locale
import javax.inject.Inject
import javax.inject.Singleton
import dagger.hilt.android.qualifiers.ApplicationContext

data class TmdbSourceImportMetadata(
    val title: String? = null,
    val coverImageUrl: String? = null
)

@Singleton
class TmdbCollectionSourceResolver @Inject constructor(
    @ApplicationContext private val appContext: Context,
    private val tmdbApi: TmdbApi,
    private val tmdbSettingsDataStore: TmdbSettingsDataStore
) {
    init {
        PublicTitlePages.storage.value = com.kovelyx.maintenance.TitlePageFiles { appContext.cacheDir }
    }

    private fun string(resId: Int): String = appContext.getString(resId)

    private val recentTitles = com.kovelyx.cloud.catalogues.RecentPublicTitles<MetaPreview>()

    private fun catalogueKey(): String = com.kovelyx.tv.core.sync.CloudflareTvCatalogueAccess.tmdbKey()
        .ifBlank { BuildConfig.TMDB_API_KEY }

    fun resolve(source: TmdbCollectionSource, page: Int = 1): Flow<NetworkResult<CatalogRow>> = flow {
        emit(NetworkResult.Loading)
        val result = runCatching {
            withContext(Dispatchers.IO) {
                require(catalogueKey().isNotBlank()) { "Accès TMDB manquant : partagez les accès catalogues depuis votre PC." }
                val language = tmdbSettingsDataStore.settings.first().language
                when (source.sourceType) {
                    TmdbCollectionSourceType.LIST -> resolveList(source, language, page)
                    TmdbCollectionSourceType.COLLECTION -> resolveCollection(source, language)
                    TmdbCollectionSourceType.PERSON,
                    TmdbCollectionSourceType.DIRECTOR -> resolvePersonCredits(source, language)
                    TmdbCollectionSourceType.COMPANY,
                    TmdbCollectionSourceType.NETWORK,
                    TmdbCollectionSourceType.DISCOVER -> resolveDiscover(source, language, page)
                }
            }
        }
        result.fold(
            onSuccess = { emit(NetworkResult.Success(it)) },
            onFailure = {
                if (it is kotlinx.coroutines.CancellationException) throw it
                emit(NetworkResult.Error(it.message ?: string(R.string.tmdb_error_load_source)))
            }
        )
    }

    suspend fun searchCompanies(query: String): List<TmdbCompanySearchResult> = withContext(Dispatchers.IO) {
        if (query.isBlank()) return@withContext emptyList()
        tmdbApi.searchCompanies(catalogueKey(), query.trim()).body()?.results.orEmpty()
    }

    suspend fun searchCollections(query: String): List<TmdbCollectionSearchResult> = withContext(Dispatchers.IO) {
        if (query.isBlank()) return@withContext emptyList()
        val language = tmdbSettingsDataStore.settings.first().language
        tmdbApi.searchCollections(catalogueKey(), query.trim(), language).body()?.results.orEmpty()
    }

    suspend fun listImportMetadata(id: Int): TmdbSourceImportMetadata = withContext(Dispatchers.IO) {
        val language = tmdbSettingsDataStore.settings.first().language
        val body = tmdbApi.getListDetails(id, catalogueKey(), language, 1).body()
            ?: error(string(R.string.tmdb_error_list_not_found))
        TmdbSourceImportMetadata(
            title = body.name?.takeIf { it.isNotBlank() }
        )
    }

    suspend fun collectionImportMetadata(id: Int): TmdbSourceImportMetadata = withContext(Dispatchers.IO) {
        val language = tmdbSettingsDataStore.settings.first().language
        val body = tmdbApi.getCollectionDetails(id, catalogueKey(), language).body()
            ?: error(string(R.string.tmdb_error_collection_not_found))
        TmdbSourceImportMetadata(
            title = body.name?.takeIf { it.isNotBlank() },
            coverImageUrl = imageUrl(body.posterPath, "w500") ?: imageUrl(body.backdropPath, "w1280")
        )
    }

    suspend fun companyImportMetadata(id: Int): TmdbSourceImportMetadata = withContext(Dispatchers.IO) {
        val body = tmdbApi.getCompanyDetails(id, catalogueKey()).body()
            ?: error(string(R.string.tmdb_error_company_not_found))
        TmdbSourceImportMetadata(
            title = body.name?.takeIf { it.isNotBlank() },
            coverImageUrl = imageUrl(body.logoPath, "w500")
        )
    }

    suspend fun networkImportMetadata(id: Int): TmdbSourceImportMetadata = withContext(Dispatchers.IO) {
        val body = tmdbApi.getNetworkDetails(id, catalogueKey()).body()
            ?: error(string(R.string.tmdb_error_network_not_found))
        TmdbSourceImportMetadata(
            title = body.name?.takeIf { it.isNotBlank() },
            coverImageUrl = imageUrl(body.logoPath, "w500")
        )
    }

    suspend fun personImportMetadata(id: Int): TmdbSourceImportMetadata = withContext(Dispatchers.IO) {
        val language = tmdbSettingsDataStore.settings.first().language
        val body = tmdbApi.getPersonDetails(id, catalogueKey(), language).body()
            ?: error(string(R.string.tmdb_error_person_not_found))
        TmdbSourceImportMetadata(
            title = body.name?.takeIf { it.isNotBlank() },
            coverImageUrl = imageUrl(body.profilePath, "w500")
        )
    }

    suspend fun searchKeywords(query: String): Map<Int, String> = withContext(Dispatchers.IO) {
        if (query.isBlank()) return@withContext emptyMap()
        tmdbApi.searchKeywords(catalogueKey(), query.trim()).body()?.results.orEmpty()
            .mapNotNull { result ->
                val name = result.name?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                result.id to name
            }
            .toMap()
    }

    suspend fun genres(mediaType: TmdbCollectionMediaType): Map<Int, String> = withContext(Dispatchers.IO) {
        val language = tmdbSettingsDataStore.settings.first().language
        val response = when (mediaType) {
            TmdbCollectionMediaType.MOVIE -> tmdbApi.getMovieGenres(catalogueKey(), language)
            TmdbCollectionMediaType.TV -> tmdbApi.getTvGenres(catalogueKey(), language)
        }
        response.body()?.genres.orEmpty().associate { it.id to it.name }
    }

    fun parseTmdbId(input: String): Int? {
        val trimmed = input.trim()
        trimmed.toIntOrNull()?.let { return it }
        return Regex("""(?:list|collection|company|network|person)/(\d+)""")
            .find(trimmed)
            ?.groupValues
            ?.getOrNull(1)
            ?.toIntOrNull()
            ?: Regex("""[?&]id=(\d+)""")
                .find(trimmed)
                ?.groupValues
                ?.getOrNull(1)
                ?.toIntOrNull()
    }

    private fun PublicTitle.preview(): MetaPreview? = TmdbListItem(
        id = id, mediaType = type, title = title, posterPath = poster, backdropPath = backdrop,
        releaseDate = date.takeIf { type == "movie" }, firstAirDate = date.takeIf { type == "tv" },
        voteAverage = rating, voteCount = votes
    ).toPreview()

    private fun disconnected(): Boolean = try {
        val manager = appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        manager != null && manager.activeNetwork == null
    } catch (_: SecurityException) {
        false
    }

    private suspend fun resolveList(source: TmdbCollectionSource, language: String, page: Int): CatalogRow {
        val id = source.tmdbId ?: error(string(R.string.tmdb_error_missing_list_id))
        // Avoid DNS, request timeouts and the remote archive on a disconnected TV.
        // Never treat a missing cache as an empty list or block a returning network.
        if (MaCollectionArchive.offset(id, page) != null && disconnected()) {
            MaCollectionArchive.offlinePage(id, page, language)?.let { saved ->
                val items = saved.titles.mapNotNull { it.preview() }
                if (items.size == saved.titles.size) {
                    return row(source, page, saved.hasMore, items.sortedFor(source.sortBy))
                }
            }
        }
        val body = try {
            tmdbApi.getListDetails(id, catalogueKey(), language, page).body()?.takeIf { it.items != null }
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        } ?: return resolveArchivedList(source, id, language, page)
            ?: error(string(R.string.tmdb_error_list_not_found))
        if (body.items.isNullOrEmpty() && MaCollectionArchive.tryEmptyPage(id, page)) {
            resolveArchivedList(source, id, language, page)?.let { return it }
        }
        val offset = MaCollectionArchive.offset(id, page)
        val publicList = offset != null
        if (offset != null && body.items.orEmpty().size in 1..20) {
            val titles = body.items.orEmpty().map { item ->
                PublicTitle(
                    item.id, item.mediaType.orEmpty(),
                    item.title?.takeIf { it.isNotBlank() } ?: item.name.orEmpty(),
                    item.posterPath, item.backdropPath, item.releaseDate ?: item.firstAirDate,
                    item.voteAverage, item.voteCount
                )
            }
            PublicTitlePages.save(id, offset, language, titles)
        }
        val items = body.items.orEmpty()
            .mapNotNull { item ->
                val preview = item.toPreview() ?: return@mapNotNull null
                if (publicList) recentTitles.remember(language, item.mediaType, item.id, preview)
                preview
            }
            .sortedFor(source.sortBy)
            .distinctBy { "${it.apiType}:${it.id}" }
        return row(
            source = source.copy(title = source.title.ifBlank { body.name ?: string(R.string.collections_editor_tmdb_default_list) }),
            page = body.page ?: page,
            hasMore = (body.page ?: page) < (body.totalPages ?: page),
            items = items
        )
    }

    private suspend fun resolveArchivedList(source: TmdbCollectionSource, id: Int, language: String, page: Int): CatalogRow? {
        val offset = MaCollectionArchive.offset(id, page) ?: return null
        return kotlinx.coroutines.withTimeoutOrNull(20_000L) {
            try {
                val snapshot = MaCollectionArchive.snapshot(id, offset) {
                    tmdbApi.getMaCollectionArchive(id, offset, MaCollectionArchive.PAGE_SIZE).body()
                } ?: return@withTimeoutOrNull null
                val saved = PublicTitlePages.read(id, offset, language)?.associateBy { it.type to it.id }
                val hydrated = MaCollectionArchive.hydrate(snapshot) { item ->
                    recentTitles.resolve(language, item.mediaType, item.mediaId) cached@{
                        saved?.get(item.mediaType to item.mediaId)?.let { title ->
                            title.preview()
                        }?.let { return@cached it }
                        val response = if (item.mediaType == "movie") {
                            tmdbApi.getMovieDetails(item.mediaId, catalogueKey(), language)
                        } else {
                            tmdbApi.getTvDetails(item.mediaId, catalogueKey(), language)
                        }
                        val details = response.body()?.takeIf { it.id == item.mediaId } ?: return@cached null
                        TmdbListItem(id = details.id, title = details.title, name = details.name,
                            originalTitle = details.originalTitle, originalName = details.originalName,
                            mediaType = item.mediaType, posterPath = details.posterPath, backdropPath = details.backdropPath,
                            overview = details.overview, releaseDate = details.releaseDate,
                            firstAirDate = details.firstAirDate, voteAverage = details.voteAverage,
                            voteCount = details.voteCount).toPreview()
                    }
                } ?: return@withTimeoutOrNull null
                row(source, page, snapshot.nextOffset != null, hydrated.sortedFor(source.sortBy))
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
        }
    }

    private suspend fun resolveCollection(source: TmdbCollectionSource, language: String): CatalogRow {
        val id = source.tmdbId ?: error(string(R.string.tmdb_error_missing_collection_id))
        val body = tmdbApi.getCollectionDetails(id, catalogueKey(), language).body()
            ?: error(string(R.string.tmdb_error_collection_not_found))
        val items = body.parts.orEmpty()
            .mapNotNull {
                val title = it.title?.takeIf { value -> value.isNotBlank() } ?: return@mapNotNull null
                MetaPreview(
                    id = "tmdb:${it.id}",
                    type = ContentType.MOVIE,
                    rawType = "movie",
                    name = title,
                    poster = imageUrl(it.posterPath, "w500") ?: imageUrl(it.backdropPath, "w780"),
                    posterShape = PosterShape.POSTER,
                    background = imageUrl(it.backdropPath, "w1280"),
                    logo = null,
                    description = it.overview?.takeIf { value -> value.isNotBlank() },
                    releaseInfo = it.releaseDate?.take(4),
                    released = it.releaseDate?.takeIf { value -> value.isNotBlank() },
                    imdbRating = it.voteAverage?.toFloat(),
                    voteCount = it.voteCount,
                    genres = emptyList()
                )
            }
            .sortedFor(source.sortBy)
        return row(
            source = source.copy(title = source.title.ifBlank { body.name ?: string(R.string.collections_editor_tmdb_collection) }),
            page = 1,
            hasMore = false,
            items = items
        )
    }

    private suspend fun resolvePersonCredits(source: TmdbCollectionSource, language: String): CatalogRow {
        val id = source.tmdbId ?: error(string(R.string.tmdb_error_missing_person_id))
        val body = tmdbApi.getPersonCombinedCredits(id, catalogueKey(), language).body()
            ?: error(string(R.string.tmdb_error_person_credits_not_found))
        val items = when (source.sourceType) {
            TmdbCollectionSourceType.DIRECTOR -> body.crew.orEmpty()
                .filter { it.job.equals("Director", ignoreCase = true) }
                .mapNotNull { it.toPreview(source.mediaType) }
            else -> body.cast.orEmpty().mapNotNull { it.toPreview(source.mediaType) }
        }
            .distinctBy { "${it.apiType}:${it.id}" }
            .sortedFor(source.sortBy)
        return row(
            source = source,
            page = 1,
            hasMore = false,
            items = items
        )
    }

    private suspend fun resolveDiscover(source: TmdbCollectionSource, language: String, page: Int): CatalogRow {
        val mediaType = if (source.sourceType == TmdbCollectionSourceType.NETWORK) {
            TmdbCollectionMediaType.TV
        } else {
            source.mediaType
        }
        val filters = source.filters
        val today = LocalDate.now().toString()
        val response = when (mediaType) {
            TmdbCollectionMediaType.MOVIE -> tmdbApi.discoverMovies(
                apiKey = catalogueKey(),
                language = language,
                page = page,
                sortBy = movieSort(source.sortBy),
                withCompanies = when (source.sourceType) {
                    TmdbCollectionSourceType.COMPANY -> source.tmdbId?.toString()
                    else -> filters.withCompanies
                },
                releaseDateLte = filters.releaseDateLte,
                voteCountGte = filters.voteCountGte,
                withGenres = filters.withGenres,
                releaseDateGte = filters.releaseDateGte,
                voteAverageGte = filters.voteAverageGte,
                voteAverageLte = filters.voteAverageLte,
                withOriginalLanguage = filters.withOriginalLanguage,
                withOriginCountry = filters.withOriginCountry,
                withKeywords = filters.withKeywords,
                withoutKeywords = filters.withoutKeywords,
                year = filters.year,
                watchRegion = if (!filters.withWatchProviders.isNullOrBlank() || !filters.withoutWatchProviders.isNullOrBlank()) {
                    filters.watchRegion?.takeIf { it.isNotBlank() } ?: "US"
                } else null,
                withWatchProviders = filters.withWatchProviders,
                withWatchMonetizationTypes = if (!filters.withWatchProviders.isNullOrBlank()) "flatrate|free|ads|rent|buy" else null,
                withoutCompanies = filters.withoutCompanies,
                withoutGenres = filters.withoutGenres,
                withoutWatchProviders = filters.withoutWatchProviders
            ).body()
            TmdbCollectionMediaType.TV -> tmdbApi.discoverTv(
                apiKey = catalogueKey(),
                language = language,
                page = page,
                sortBy = tvSort(source.sortBy),
                withCompanies = when (source.sourceType) {
                    TmdbCollectionSourceType.COMPANY -> source.tmdbId?.toString()
                    else -> filters.withCompanies
                },
                withNetworks = when (source.sourceType) {
                    TmdbCollectionSourceType.NETWORK -> source.tmdbId?.toString()
                    else -> filters.withNetworks
                },
                firstAirDateLte = filters.releaseDateLte ?: if (source.sourceType == TmdbCollectionSourceType.NETWORK) today else null,
                withStatus = if (source.sourceType == TmdbCollectionSourceType.NETWORK) "0|3|4" else null,
                voteCountGte = filters.voteCountGte,
                withGenres = filters.withGenres,
                firstAirDateGte = filters.releaseDateGte,
                voteAverageGte = filters.voteAverageGte,
                voteAverageLte = filters.voteAverageLte,
                withOriginalLanguage = filters.withOriginalLanguage,
                withOriginCountry = filters.withOriginCountry,
                withKeywords = filters.withKeywords,
                withoutKeywords = filters.withoutKeywords,
                firstAirDateYear = filters.year,
                watchRegion = if (!filters.withWatchProviders.isNullOrBlank() || !filters.withoutWatchProviders.isNullOrBlank()) {
                    filters.watchRegion?.takeIf { it.isNotBlank() } ?: "US"
                } else null,
                withWatchProviders = filters.withWatchProviders,
                withWatchMonetizationTypes = if (!filters.withWatchProviders.isNullOrBlank()) "flatrate|free|ads|rent|buy" else null,
                withoutCompanies = filters.withoutCompanies,
                withoutGenres = filters.withoutGenres,
                withoutWatchProviders = filters.withoutWatchProviders
            ).body()
        } ?: error(string(R.string.tmdb_error_discover_no_data))
        val items = response.results.orEmpty().mapNotNull { it.toPreview(mediaType) }.distinctBy { it.id }
        return row(
            source = source.copy(mediaType = mediaType),
            page = response.page ?: page,
            hasMore = (response.page ?: page) < (response.totalPages ?: page) && items.isNotEmpty(),
            items = items
        )
    }

    private fun row(source: TmdbCollectionSource, page: Int, hasMore: Boolean, items: List<MetaPreview>): CatalogRow {
        val mediaType = if (source.mediaType == TmdbCollectionMediaType.TV) "series" else source.mediaType.value
        return CatalogRow(
            addonId = "tmdb",
            addonName = "TMDB",
            addonBaseUrl = "",
            catalogId = source.key(),
            catalogName = source.title,
            type = ContentType.fromString(mediaType),
            rawType = mediaType,
            items = items,
            isLoading = false,
            hasMore = hasMore,
            currentPage = page,
            supportsSkip = hasMore,
            skipStep = 20
        )
    }

    private fun List<MetaPreview>.sortedFor(sortBy: String): List<MetaPreview> {
        return when (sortBy) {
            TmdbCollectionSort.ORIGINAL.value -> this
            TmdbCollectionSort.VOTE_AVERAGE_DESC.value -> sortedWith(
                compareByDescending<MetaPreview> { it.imdbRating ?: -1f }
                    .thenByDescending { it.releaseInfo ?: "" }
            )
            TmdbCollectionSort.VOTE_COUNT_DESC.value -> sortedWith(
                compareByDescending<MetaPreview> { it.voteCount ?: -1 }
                    .thenByDescending { it.imdbRating ?: -1f }
            )
            TmdbCollectionSort.RELEASE_DATE_DESC.value,
            TmdbCollectionSort.FIRST_AIR_DATE_DESC.value -> sortedByDescending { it.releaseInfo ?: "" }
            TmdbCollectionSort.POPULAR_DESC.value -> this
            else -> this
        }
    }

    private fun TmdbListItem.toPreview(): MetaPreview? {
        val media = mediaType?.lowercase(Locale.US)
        val contentType = when (media) {
            "tv" -> ContentType.SERIES
            else -> ContentType.MOVIE
        }
        val rawType = if (contentType == ContentType.SERIES) "series" else "movie"
        val title = title?.takeIf { it.isNotBlank() }
            ?: name?.takeIf { it.isNotBlank() }
            ?: originalTitle?.takeIf { it.isNotBlank() }
            ?: originalName?.takeIf { it.isNotBlank() }
            ?: return null
        return MetaPreview(
            id = "tmdb:$id",
            type = contentType,
            rawType = rawType,
            name = title,
            poster = imageUrl(posterPath, "w500") ?: imageUrl(backdropPath, "w780"),
            posterShape = PosterShape.POSTER,
            background = imageUrl(backdropPath, "w1280"),
            logo = null,
            description = overview?.takeIf { it.isNotBlank() },
            releaseInfo = (releaseDate ?: firstAirDate)?.take(4),
            released = (releaseDate ?: firstAirDate)?.takeIf { it.isNotBlank() },
            imdbRating = voteAverage?.toFloat(),
            voteCount = voteCount,
            genres = emptyList()
        )
    }

    private fun TmdbDiscoverResult.toPreview(mediaType: TmdbCollectionMediaType): MetaPreview? {
        val title = title?.takeIf { it.isNotBlank() }
            ?: name?.takeIf { it.isNotBlank() }
            ?: originalTitle?.takeIf { it.isNotBlank() }
            ?: originalName?.takeIf { it.isNotBlank() }
            ?: return null
        val contentType = if (mediaType == TmdbCollectionMediaType.TV) ContentType.SERIES else ContentType.MOVIE
        val rawType = if (mediaType == TmdbCollectionMediaType.TV) "series" else "movie"
        return MetaPreview(
            id = "tmdb:$id",
            type = contentType,
            rawType = rawType,
            name = title,
            poster = imageUrl(posterPath, "w500") ?: imageUrl(backdropPath, "w780"),
            posterShape = PosterShape.POSTER,
            background = imageUrl(backdropPath, "w1280"),
            logo = null,
            description = overview?.takeIf { it.isNotBlank() },
            releaseInfo = when (mediaType) {
                TmdbCollectionMediaType.MOVIE -> releaseDate?.take(4)
                TmdbCollectionMediaType.TV -> firstAirDate?.take(4)
            },
            released = when (mediaType) {
                TmdbCollectionMediaType.MOVIE -> releaseDate?.takeIf { it.isNotBlank() }
                TmdbCollectionMediaType.TV -> firstAirDate?.takeIf { it.isNotBlank() }
            },
            imdbRating = voteAverage?.toFloat(),
            voteCount = voteCount,
            genres = emptyList()
        )
    }

    private fun TmdbPersonCreditCast.toPreview(mediaType: TmdbCollectionMediaType): MetaPreview? {
        if (!matchesMediaType(mediaType, this.mediaType)) return null
        val title = title?.takeIf { it.isNotBlank() }
            ?: name?.takeIf { it.isNotBlank() }
            ?: return null
        val contentType = if (mediaType == TmdbCollectionMediaType.TV) ContentType.SERIES else ContentType.MOVIE
        val rawType = if (mediaType == TmdbCollectionMediaType.TV) "series" else "movie"
        return MetaPreview(
            id = "tmdb:$id",
            type = contentType,
            rawType = rawType,
            name = title,
            poster = imageUrl(posterPath, "w500") ?: imageUrl(backdropPath, "w780"),
            posterShape = PosterShape.POSTER,
            background = imageUrl(backdropPath, "w1280"),
            logo = null,
            description = overview?.takeIf { it.isNotBlank() },
            releaseInfo = when (mediaType) {
                TmdbCollectionMediaType.MOVIE -> releaseDate?.take(4)
                TmdbCollectionMediaType.TV -> firstAirDate?.take(4)
            },
            released = when (mediaType) {
                TmdbCollectionMediaType.MOVIE -> releaseDate?.takeIf { it.isNotBlank() }
                TmdbCollectionMediaType.TV -> firstAirDate?.takeIf { it.isNotBlank() }
            },
            imdbRating = voteAverage?.toFloat(),
            voteCount = voteCount,
            genres = emptyList()
        )
    }

    private fun TmdbPersonCreditCrew.toPreview(mediaType: TmdbCollectionMediaType): MetaPreview? {
        if (!matchesMediaType(mediaType, this.mediaType)) return null
        val title = title?.takeIf { it.isNotBlank() }
            ?: name?.takeIf { it.isNotBlank() }
            ?: return null
        val contentType = if (mediaType == TmdbCollectionMediaType.TV) ContentType.SERIES else ContentType.MOVIE
        val rawType = if (mediaType == TmdbCollectionMediaType.TV) "series" else "movie"
        return MetaPreview(
            id = "tmdb:$id",
            type = contentType,
            rawType = rawType,
            name = title,
            poster = imageUrl(posterPath, "w500") ?: imageUrl(backdropPath, "w780"),
            posterShape = PosterShape.POSTER,
            background = imageUrl(backdropPath, "w1280"),
            logo = null,
            description = overview?.takeIf { it.isNotBlank() },
            releaseInfo = when (mediaType) {
                TmdbCollectionMediaType.MOVIE -> releaseDate?.take(4)
                TmdbCollectionMediaType.TV -> firstAirDate?.take(4)
            },
            released = when (mediaType) {
                TmdbCollectionMediaType.MOVIE -> releaseDate?.takeIf { it.isNotBlank() }
                TmdbCollectionMediaType.TV -> firstAirDate?.takeIf { it.isNotBlank() }
            },
            imdbRating = voteAverage?.toFloat(),
            voteCount = voteCount,
            genres = emptyList()
        )
    }

    private fun TmdbCollectionSource.key(): String {
        return buildString {
            append("tmdb_")
            append(sourceType.name.lowercase(Locale.US))
            tmdbId?.let {
                append("_")
                append(it)
            }
            append("_")
            append(mediaType.value)
            append("_")
            append(sortBy.replace('.', '_'))
            filters.hashCode().takeIf { sourceType == TmdbCollectionSourceType.DISCOVER }?.let {
                append("_")
                append(it.toUInt().toString(16))
            }
        }
    }

    private fun matchesMediaType(expected: TmdbCollectionMediaType, actual: String?): Boolean {
        return when (expected) {
            TmdbCollectionMediaType.MOVIE -> actual == "movie"
            TmdbCollectionMediaType.TV -> actual == "tv"
        }
    }

    private fun movieSort(sortBy: String): String {
        return when (sortBy) {
            "first_air_date.desc" -> "primary_release_date.desc"
            // "original" orders lists and sagas. TMDB Discover (studios) does not know it.
            TmdbCollectionSort.ORIGINAL.value -> TmdbCollectionSort.POPULAR_DESC.value
            TmdbCollectionSort.VOTE_COUNT_DESC.value -> TmdbCollectionSort.VOTE_COUNT_DESC.value
            else -> sortBy.ifBlank { "popularity.desc" }
        }
    }

    private fun tvSort(sortBy: String): String {
        return when (sortBy) {
            "primary_release_date.desc" -> "first_air_date.desc"
            // "original" orders lists and sagas. TMDB Discover (studios) does not know it.
            TmdbCollectionSort.ORIGINAL.value -> TmdbCollectionSort.POPULAR_DESC.value
            TmdbCollectionSort.VOTE_COUNT_DESC.value -> TmdbCollectionSort.VOTE_COUNT_DESC.value
            else -> sortBy.ifBlank { "popularity.desc" }
        }
    }

    private fun imageUrl(path: String?, size: String): String? {
        val clean = path?.takeIf { it.isNotBlank() } ?: return null
        return "https://image.tmdb.org/t/p/$size$clean"
    }
}
