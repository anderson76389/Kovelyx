package com.kovelyx.app.features.mdblist

import kotlinx.coroutines.CancellationException
import com.kovelyx.app.features.details.EpisodeRating
import com.kovelyx.app.features.details.MetaDetails

object MdbListMetadataService {
    const val PROVIDER_IMDB = "imdb"
    const val PROVIDER_TMDB = "tmdb"
    const val PROVIDER_TOMATOES = "tomatoes"
    const val PROVIDER_METACRITIC = "metacritic"
    const val PROVIDER_TRAKT = "trakt"
    const val PROVIDER_LETTERBOXD = "letterboxd"
    const val PROVIDER_AUDIENCE = "audience"
    const val PROVIDER_MAL = "mal"

    val PROVIDER_PRIORITY_ORDER = listOf(
        PROVIDER_IMDB,
        PROVIDER_TMDB,
        PROVIDER_TOMATOES,
        PROVIDER_METACRITIC,
        PROVIDER_TRAKT,
        PROVIDER_LETTERBOXD,
        PROVIDER_AUDIENCE,
        PROVIDER_MAL,
    )

    private val ratingsRepository = lazy { MdbListRatingsRepository(MdbListTracker.ratings) }
    private val repository by ratingsRepository
    private val imdbRegex = Regex("tt\\d+")

    private val catalogueId = Regex("""(tmdb|tvdb|mal):([0-9]+)(?::.*)?""", RegexOption.IGNORE_CASE)

    private fun mediaId(meta: MetaDetails, fallback: String): String? {
        val ids = listOf(meta.id, fallback, meta.imdbId)
        ids.firstNotNullOfOrNull(::extractImdbId)?.let { return it }
        return ids.filterNotNull().firstNotNullOfOrNull { id ->
            catalogueId.matchEntire(id.trim())?.let { match ->
                "${match.groupValues[1].lowercase()}:${match.groupValues[2]}"
            }
        }
    }

    fun shouldFetchForMeta(
        meta: MetaDetails,
        fallbackItemId: String,
        settings: MdbListSettings,
    ): Boolean {
        if (!settings.isActive) return false
        if (settings.enabledProvidersInPriorityOrder().isEmpty()) return false
        return mediaId(meta, fallbackItemId) != null
    }

    suspend fun enrichMeta(
        meta: MetaDetails,
        fallbackItemId: String,
        settings: MdbListSettings,
    ): MetaDetails {
        if (!shouldFetchForMeta(meta, fallbackItemId, settings)) {
            return meta.copy(externalRatings = emptyList())
        }
        val credential = settings.credential ?: return meta.copy(externalRatings = emptyList())

        val id = mediaId(meta, fallbackItemId)
            ?: return meta.copy(externalRatings = emptyList())
        val mediaType = if (id.startsWith("mal:")) "any" else toMdbListMediaType(meta.type)
        val enabledProviders = settings.enabledProvidersInPriorityOrder()

        val ratings = repository.getRatings(
            imdbId = id,
            mediaType = mediaType,
            credential = credential,
            providers = enabledProviders,
        )

        return meta.copy(externalRatings = ratings)
    }

    internal suspend fun imdbEpisodes(meta: MetaDetails, fallback: String, settings: MdbListSettings): Map<Pair<Int, Int>, EpisodeRating> {
        val credential = settings.credential ?: return emptyMap()
        if (!settings.enabled) return emptyMap()
        val id = mediaId(meta, fallback) ?: return emptyMap()
        val type = if (id.startsWith("mal:")) "any" else "show"
        return try {
            val payload = MdbListTracker.ratings.getMedia(type, id, credential, append = "episode_ratings")
            MdbListTracker.ratings.checkCredential(credential)
            parseMdbListImdbEpisodes(payload)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            emptyMap()
        }
    }

    fun clearCache() {
        if (ratingsRepository.isInitialized()) repository.clearCache()
    }

    private fun extractImdbId(value: String?): String? {
        if (value.isNullOrBlank()) return null
        return imdbRegex.find(value)?.value
    }

    private fun toMdbListMediaType(metaType: String): String {
        val normalized = metaType.trim().lowercase()
        return if (normalized == "movie") "movie" else "show"
    }
}
