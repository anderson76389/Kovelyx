@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER")

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import com.nuvio.app.core.ui.NuvioContinueWatchingActionSheet
import com.nuvio.app.core.ui.NuvioCardDepthSurface
import com.nuvio.app.core.ui.NuvioPosterZoomActionOverlay
import com.nuvio.app.core.ui.PosterZoomAnchor
import com.nuvio.app.core.ui.PosterZoomAnchorHolder
import com.nuvio.app.core.ui.PosterZoomOverlayAction
import com.nuvio.app.core.ui.PosterZoomOverlayCoordinator
import com.nuvio.app.core.ui.localizedContinueWatchingSubtitle
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Replay
import dev.chrisbanes.haze.hazeSource
import dev.chrisbanes.haze.rememberHazeState
import nuvio.composeapp.generated.resources.Res
import nuvio.composeapp.generated.resources.cw_action_go_to_details
import nuvio.composeapp.generated.resources.cw_action_remove
import nuvio.composeapp.generated.resources.cw_action_start_from_beginning
import nuvio.composeapp.generated.resources.hero_mark_watched
import nuvio.composeapp.generated.resources.play_manually
import org.jetbrains.compose.resources.stringResource
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.nuvio.app.AppScreenTab
import com.nuvio.app.DesktopHoverSidebar
import com.nuvio.app.features.home.components.HomeContinueWatchingSection
import com.nuvio.app.features.tracking.WatchProgressSource
import com.nuvio.app.features.watchprogress.ContinueWatchingItem
import com.nuvio.app.features.watchprogress.ContinueWatchingSectionStyle

@Composable
fun continueWatchingReference(mode: String, poster: String) {
    val style = when(mode) {
        "cw-wide" -> ContinueWatchingSectionStyle.Wide
        "cw-poster", "cw-actions-s2e1", "cw-actions-movie", "cw-actions-s2e1-zoom", "cw-actions-movie-zoom" -> ContinueWatchingSectionStyle.Poster
        else -> ContinueWatchingSectionStyle.Card
    }
    val rows = listOf(
        ContinueWatchingItem(
            parentMetaId="tt0000002", parentMetaType="series", videoId="tt0000002:2:1",
            title="Fixture show", subtitle="S2 E1 • New season", imageUrl=poster, background=poster,
            seasonNumber=2, episodeNumber=1, episodeTitle="New season",
            resumePositionMs=30000L, durationMs=120000L, progressFraction=0.25f,
        ),
        ContinueWatchingItem(
            parentMetaId="tt0000001", parentMetaType="movie", videoId="tt0000001",
            title="Fixture movie", subtitle="", imageUrl=poster, poster=poster,
            resumePositionMs=18000L, durationMs=120000L, progressFraction=0.15f,
        ),
    )
    var actionItem by remember { mutableStateOf<ContinueWatchingItem?>(null) }
    var zoomAnchor by remember { mutableStateOf<PosterZoomAnchor?>(null) }
    val haze = rememberHazeState()
    Box {
        Box(modifier = if (zoomAnchor != null) Modifier.hazeSource(state=haze) else Modifier) {
            HomeContinueWatchingSection(items=rows, style=style, dataSourceKey=WatchProgressSource.NUVIO_SYNC,
                useEpisodeThumbnails=true, blurNextUp=true, modifier=Modifier.padding(start=68.dp),
                sectionPadding=24.dp, onItemClick={}, onItemLongPress={item ->
                    if (mode.startsWith("cw-actions-")) {
                        val realAnchor = PosterZoomAnchorHolder.consume()
                        if (mode.endsWith("-zoom")) zoomAnchor=checkNotNull(realAnchor)
                        else if (realAnchor != null) PosterZoomOverlayCoordinator.hide()
                        actionItem=item
                    }
                })
            DesktopHoverSidebar(AppScreenTab.Home, {}, {}, {},backgroundAlpha=0f)
        }
        val item = actionItem
        val anchor = zoomAnchor
        if (item != null && anchor != null) NuvioPosterZoomActionOverlay(
            imageUrl=anchor.imageUrl ?: item.poster ?: item.imageUrl,
            title=item.title, subtitle=localizedContinueWatchingSubtitle(item),
            depthSurface=NuvioCardDepthSurface.ContinueWatching,
            anchor=anchor, hazeState=haze,
            actions=listOf(
                PosterZoomOverlayAction(icon=Icons.Default.Info,label=stringResource(Res.string.cw_action_go_to_details),onSelected={}),
                PosterZoomOverlayAction(icon=Icons.Default.PlayArrow,label=stringResource(Res.string.play_manually),onSelected={}),
                PosterZoomOverlayAction(icon=Icons.Default.Replay,label=stringResource(Res.string.cw_action_start_from_beginning),onSelected={}),
                PosterZoomOverlayAction(icon=Icons.Default.CheckCircle,label=stringResource(Res.string.hero_mark_watched),onSelected={}),
                PosterZoomOverlayAction(icon=Icons.Default.DeleteOutline,label=stringResource(Res.string.cw_action_remove),isDestructive=true,onSelected={}),
            ),
            onDismissed={actionItem=null;zoomAnchor=null},
        ) else if (mode.startsWith("cw-actions-")) NuvioContinueWatchingActionSheet(
            item=actionItem, showManualPlayOption=true,
            onDismiss={actionItem=null}, onOpenDetails={},
            onStartFromBeginning={}, onPlayManually={}, onMarkWatched={}, onRemove={})
    }
}
