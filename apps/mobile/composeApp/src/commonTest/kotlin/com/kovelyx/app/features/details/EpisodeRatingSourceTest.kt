package com.kovelyx.app.features.details

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class EpisodeRatingSourceTest {
    @Test fun readsImdbScoresFromIndividualCatalogueEpisodes() {
        val episodes = MetaDetailsParser.parse(
            """{"meta":{"id":"series-id","type":"series","name":"Series","videos":[
                {"id":"one","title":"One","imdbRating":"8.7","rating":7.0},
                {"id":"two","title":"Two","imdbRating":12,"rating":6.2},
                {"id":"three","title":"Three"}
            ]}}"""
        ).videos
        val tmdb = EpisodeRating(8.0, "TMDB")
        assertEquals(EpisodeRating(8.7, "IMDb"), episodes[0].displayEpisodeRating(tmdb))
        assertEquals(EpisodeRating(6.2, "Addon"), episodes[1].displayEpisodeRating(null))
        assertNull(episodes[2].displayEpisodeRating(null))
    }

    @Test fun preservesSourceAndRejectsInvalidScores() {
        assertEquals(EpisodeRating(8.7, "TMDB"), validEpisodeRating(8.7, "TMDB"))
        assertEquals(EpisodeRating(9.1, "IMDb"), validEpisodeRating(9.1, "IMDb"))
        assertNull(validEpisodeRating(0.0, "TMDB"))
        assertNull(validEpisodeRating(10.1, "IMDb"))
        assertNull(validEpisodeRating(Double.NaN, "IMDb"))
        assertNull(validEpisodeRating(null, "Addon"))
    }
}
