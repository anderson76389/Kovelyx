package com.kovelyx.app.features.details

enum class EpisodeRatingsVisibility {
    SHOW_ALL,
    IMDB_ONLY,
    HIDE_EPISODES,
    HIDE_UNWATCHED_EPISODES;

    val showRatings: Boolean
        get() = this != HIDE_EPISODES

    fun showRating(isWatched: Boolean, source: String? = null): Boolean = when (this) {
        SHOW_ALL -> true
        IMDB_ONLY -> source == "IMDb"
        HIDE_EPISODES -> false
        HIDE_UNWATCHED_EPISODES -> isWatched
    }

    companion object {
        fun parse(value: String): EpisodeRatingsVisibility =
            entries.firstOrNull { it.name == value } ?: SHOW_ALL
    }
}
