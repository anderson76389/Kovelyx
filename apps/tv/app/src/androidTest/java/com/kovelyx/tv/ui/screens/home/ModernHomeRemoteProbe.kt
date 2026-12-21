package com.kovelyx.tv.ui.screens.home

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
    rule.setContent {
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
    repeat(10) { move(Key.DirectionRight) }
    assertEquals("row-0" to 10, focus.get())
    repeat(3) { move(Key.DirectionLeft) }
    assertEquals("row-0" to 7, focus.get())
    move(Key.DirectionDown)
    assertEquals("row-1", focus.get().first)
    move(Key.DirectionUp)
    assertEquals("row-0" to 7, focus.get())
}
