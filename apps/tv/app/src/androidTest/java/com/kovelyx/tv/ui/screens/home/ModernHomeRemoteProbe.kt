package com.kovelyx.tv.ui.screens.home

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.os.Handler
import android.os.HandlerThread
import android.view.FrameMetrics
import android.view.Window
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.junit4.ComposeContentTestRule
import androidx.compose.ui.test.isFocused
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.pressKey
import com.kovelyx.tv.ui.theme.KovelyxTheme
import com.kovelyx.tv.ui.util.StableList
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assert.assertEquals

/** Exercise production lazy rows and focus handling without accounts, network art or playback. */
internal fun verifyModernHomeRemote(rule: ComposeContentTestRule) {
    val rows = List(12) { row ->
        val cards = List(40) { index ->
            val key = "movie-$row-$index"
            ModernCarouselItem(
                key = key, title = key, subtitle = null, imageUrl = null,
                heroPreview = HeroPreview(
                    title = key, logo = null, description = null, contentTypeText = null,
                    yearText = null, imdbText = null, genres = StableList(),
                    poster = null, backdrop = null, imageUrl = null
                ),
                payload = ModernPayload.Catalog(key, key, "movie", "", key, null, "movie")
            )
        }
        HeroCarouselRow("row-$row", "Catalogue $row", row, StableList(cards))
    }
    val presentation = ModernHomePresentationState(StableList(rows), buildCarouselRowLookups(rows))
    val focus = AtomicReference<Pair<String, Int>>()
    lateinit var window: Window
    rule.setContent {
        val context = LocalView.current.context
        window = generateSequence<Context>(context) { (it as? ContextWrapper)?.baseContext }
            .filterIsInstance<Activity>().first().window
        KovelyxTheme {
            ModernHomeContent(
                uiState = HomeUiState(
                    isLoading = false,
                    focusedPosterBackdropExpandDelaySeconds = 2,
                    modernLandscapePostersEnabled = true,
                    focusedPosterBackdropTrailerEnabled = true,
                    focusedPosterBackdropTrailerPlaybackTarget =
                        com.kovelyx.tv.domain.model.FocusedPosterTrailerPlaybackTarget.EXPANDED_CARD
                ),
                modernPresentation = presentation,
                focusState = HomeScreenFocusState(),
                onNavigateToDetail = { _, _, _ -> },
                onContinueWatchingClick = {},
                onRequestTrailerPreview = { _, _, _, _ -> },
                onLoadMoreCatalog = { _, _, _ -> },
                onRemoveContinueWatching = { _, _, _, _ -> },
                onSaveFocusState = { _, _, _, _, _, _, _, _ -> },
                onRowItemFocusedCallback = { row, index, _ -> focus.set(row to index) }
            )
        }
    }

    fun move(key: Key) {
        rule.onRoot().performKeyInput { pressKey(key) }
        rule.waitForIdle()
    }
    rule.waitForIdle()
    assertEquals("row-0" to 0, focus.get())
    fun focusedBounds() = rule.onNode(isFocused()).fetchSemanticsNode().boundsInRoot
    val beforeIdle = focusedBounds()
    rule.mainClock.advanceTimeBy(3500L)
    rule.waitForIdle()
    assertEquals("Card must stay in place after the trailer delay", beforeIdle, focusedBounds())
    // Collect actual window timings independently of the Compose test clock.
    // The software GPU is not a physical TV. Report durations, never infer FPS.
    val thread = HandlerThread("home-frame-metrics").apply { start() }
    val durations = java.util.concurrent.ConcurrentLinkedQueue<Long>()
    val drops = java.util.concurrent.atomic.AtomicInteger()
    val listener = Window.OnFrameMetricsAvailableListener { _, metrics, skipped ->
        drops.addAndGet(skipped)
        val ns = metrics.getMetric(FrameMetrics.TOTAL_DURATION)
        if (ns > 0) durations.add(ns)
    }
    try {
        rule.runOnIdle { window.addOnFrameMetricsAvailableListener(listener, Handler(thread.looper)) }
        try {
            repeat(10) { move(Key.DirectionRight) }
            assertEquals("row-0" to 10, focus.get())
            repeat(3) { move(Key.DirectionLeft) }
            assertEquals("row-0" to 7, focus.get())
            move(Key.DirectionDown)
            assertEquals("row-1", focus.get().first)
            move(Key.DirectionUp)
            assertEquals("row-0" to 7, focus.get())
        } finally {
            rule.runOnIdle { window.removeOnFrameMetricsAvailableListener(listener) }
        }
    } finally {
        thread.quitSafely()
        thread.join(2000L)
    }
    val frames = durations.sorted()
    check(frames.isNotEmpty()) { "No rendered home frames recorded" }
    val report = "Home rows 480 cards, 15 keys, frames=${frames.size}, " +
        "p50_us=${frames[frames.size / 2] / 1000}, p95_us=${frames[frames.lastIndex * 95 / 100] / 1000}, " +
        "metricsDropped=${drops.get()}"
    android.util.Log.i("KovelyxHomeProbe", report)
    println(report)
    val settled = focusedBounds()
    rule.mainClock.advanceTimeBy(3500L)
    rule.waitForIdle()
    assertEquals("row-0" to 7, focus.get())
    assertEquals("No delayed expansion after moving", settled, focusedBounds())
}
