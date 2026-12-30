@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")

import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.nuvio.app.features.details.MetaDetails
import com.nuvio.app.features.details.MetaVideo
import com.nuvio.app.features.details.components.DetailSeriesContent
import com.nuvio.app.features.watchprogress.WatchProgressEntry

@Composable
fun SeriesEpisodesReference(width: Int, thumbnail: String) {
    val id = "tt0000042"
    val pad = if (width >= 1024) 28 else 16
    fun video(season: Int, ep: Int, title: String, date: String, available: Boolean = true) =
        MetaVideo(id = "$id:$season:$ep", title = title, released = date,
            season = season, episode = ep, thumbnail = thumbnail, available = available,
            overview = "A loopback episode fixture.")
    DetailSeriesContent(
        meta = MetaDetails(id = id, type = "series", name = "Fixture series", videos = listOf(
            video(0, 1, "Special fixture", "2020-01-01"),
            video(1, 3, "Third signal", "2020-01-17"),
            video(1, 1, "First signal", "2020-01-03"),
            video(1, 2, "Second signal", "2020-01-10"),
            video(1, 4, "Fourth signal", "2020-01-24"),
            video(2, 1, "New season", "2021-01-07"),
            video(2, 2, "Future signal", "2099-01-14"),
            video(2, 3, "Missing source", "2021-01-21", false),
        )),
        modifier = Modifier.padding(start = pad.dp, end = pad.dp, top = 70.dp),
        horizontalScrollPadding = pad.dp,
        preferredSeasonNumber = 1,
        progressByVideoId = mapOf("$id:1:1" to WatchProgressEntry(
            contentType = "series", parentMetaId = id, parentMetaType = "series",
            videoId = "$id:1:1", title = "Fixture series", seasonNumber = 1, episodeNumber = 1,
            lastPositionMs = 30_000L, durationMs = 120_000L, lastUpdatedEpochMs = 0L,
        )),
        onEpisodeClick = {},
        onEpisodeLongPress = {},
        onSeasonLongPress = {},
    )
}
