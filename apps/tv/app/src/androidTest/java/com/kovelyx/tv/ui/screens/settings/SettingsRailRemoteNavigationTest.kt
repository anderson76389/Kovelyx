package com.kovelyx.tv.ui.screens.settings

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.remember
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.pressKey
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.kovelyx.tv.ui.theme.KovelyxTheme
import com.kovelyx.maintenance.ui.androidProfileThumbnail
import com.kovelyx.maintenance.ui.profilePaletteArgb
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Actual Compose TV rail: all five settings pairs, D-pad and OK, no persistent writes. */
@RunWith(AndroidJUnit4::class)
class SettingsRailRemoteNavigationTest {
    @get:Rule val composeRule = createComposeRule()

    @Test fun profileGifUsesFirstFrameInsteadOfDefaultBlue() {
        val context = androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().targetContext
        val file = java.io.File.createTempFile("palette", ".gif", context.cacheDir)
        try {
            // Same red/blue two-frame fixture as Desktop ProfileGifFramesTest.
            file.writeBytes(android.util.Base64.decode(
                "R0lGODlhAgACAIEAAP8AAAAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAAAgACAAAIBgABCAQQEAAh+QQBFAABACwAAAAAAgACAIEAAP8AAAAAAAAAAAAIBgABCAQQEAA7",
                android.util.Base64.DEFAULT
            ))
            val image = kotlinx.coroutines.runBlocking {
                requireNotNull(androidProfileThumbnail(context, file.toURI().toString()))
            }
            val pixels = IntArray(image.width * image.height)
            image.readPixels(pixels)
            assertEquals(0xffdc0000.toInt(), profilePaletteArgb(pixels))
        } finally {
            file.delete()
        }
    }

    @Test fun modernHomeFollowsRemoteAcrossCardsAndRows() =
        com.kovelyx.tv.ui.screens.home.verifyModernHomeRemote(composeRule)

    @Test fun accountAndProfilesCanBeNavigated() = checkPair("Compte", "Profils")
    @Test fun appearanceAndLayoutCanBeNavigated() = checkPair("Apparence", "Disposition")
    @Test fun discoveryAndPlaybackCanBeNavigated() = checkPair("Contenu", "Lecture")
    @Test fun integrationsAndTrackingCanBeNavigated() = checkPair("Intégrations", "Suivi")
    @Test fun advancedAndAboutCanBeNavigated() = checkPair("Avancé", "À propos")

    private fun checkPair(first: String, second: String) {
        val presses = mutableListOf<String>()
        lateinit var firstFocus: FocusRequester
        composeRule.setContent {
            KovelyxTheme {
                firstFocus = remember { FocusRequester() }
                Column {
                    SettingsRailButton(
                        title = first,
                        isSelected = true,
                        onClick = { presses.add(first) },
                        focusRequester = firstFocus
                    )
                    SettingsRailButton(
                        title = second,
                        isSelected = false,
                        onClick = { presses.add(second) }
                    )
                }
            }
        }
        composeRule.onNodeWithContentDescription(first).assertExists()
        composeRule.onNodeWithContentDescription(second).assertExists()
        composeRule.runOnIdle { firstFocus.requestFocus() }
        composeRule.onRoot().performKeyInput { pressKey(Key.DirectionDown) }
        composeRule.onRoot().performKeyInput { pressKey(Key.Enter) }
        composeRule.runOnIdle { assertEquals(listOf(second), presses) }
    }
}
