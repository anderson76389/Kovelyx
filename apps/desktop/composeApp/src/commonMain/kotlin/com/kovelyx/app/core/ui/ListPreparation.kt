@file:OptIn(ExperimentalFoundationApi::class)

package com.kovelyx.app.core.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.lazy.LazyListPrefetchStrategy
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.layout.LazyLayoutCacheWindow
import androidx.compose.foundation.lazy.layout.NestedPrefetchScope
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import com.kovelyx.app.isDesktop
import kotlin.math.ceil

// Slightly narrower than the default poster and its gap, so that a whole row is covered.
private val NarrowPosterStep = 170.dp
private const val MaxPreparedPosters = 14

// One screen ahead, prepared while nothing moves, and half a screen kept behind.
private val desktopPageWindow = LazyLayoutCacheWindow(aheadFraction = 1f, behindFraction = 0.5f)

/**
 * State of a page made of poster rows. On a PC the next screen of rows is prepared at rest, so
 * the first turn of the mouse wheel does not build them while the page is already moving.
 */
@Composable
internal fun rememberShelfPageListState(): LazyListState =
    if (isDesktop) rememberLazyListState(cacheWindow = desktopPageWindow) else rememberLazyListState()

/**
 * State of one row of posters. Compose prepares two items of a row that is about to appear and
 * builds the others at once with it; a PC window shows many more than two.
 */
@Composable
internal fun rememberShelfListState(): LazyListState {
    if (!isDesktop) return rememberLazyListState()
    val windowWidth = LocalWindowInfo.current.containerSize.width
    val posterStep = with(LocalDensity.current) { NarrowPosterStep.toPx() }
    val visiblePosters = ceil(windowWidth / posterStep).toInt().coerceIn(2, MaxPreparedPosters)
    val strategy = remember(visiblePosters) { PosterRowPrefetchStrategy(visiblePosters) }
    return rememberLazyListState(prefetchStrategy = strategy)
}

/** Also measures each poster on its own, instead of the whole row in a single long step. */
private class PosterRowPrefetchStrategy(
    private val visiblePosters: Int,
) : LazyListPrefetchStrategy by LazyListPrefetchStrategy(visiblePosters) {
    override fun NestedPrefetchScope.onNestedPrefetch(firstVisibleItemIndex: Int) {
        repeat(visiblePosters) { offset ->
            // The constraints a row gives its items inside a vertical page.
            schedulePrecompositionAndPremeasure(firstVisibleItemIndex + offset, Constraints())
        }
    }
}
