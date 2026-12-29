package com.kovelyx.maintenance.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class AnimatedWordmarkTest {
    @Test
    fun introEndsOnTheStaticLogo() {
        val end = WordmarkIntroFrames

        assertEquals(1f, WordmarkMotion.symbolScale.at(end), 0.001f)
        assertEquals(0f, WordmarkMotion.symbolRotation.at(end), 0.001f)
        assertEquals(1f, WordmarkMotion.symbolTravel.at(end), 0.001f)
        assertEquals(0f, WordmarkMotion.split.at(end), 0.001f)
        assertEquals(0f, WordmarkMotion.nameOffset.at(end), 0.001f)
        assertEquals(1f, WordmarkMotion.nameWidth.at(end), 0.001f)
        WordmarkShapes.letters.indices.forEach { letter ->
            assertEquals(1f, WordmarkMotion.growth(end, letter), 0.001f)
            assertEquals(1f, WordmarkMotion.bounce(end, letter), 0.001f)
        }
    }

    @Test
    fun symbolSpinsAloneInTheCentreThenLettersGrowInOrder() {
        assertEquals(0f, WordmarkMotion.symbolTravel.at(12f), 0.001f)
        assertEquals(1f, WordmarkMotion.split.at(12f), 0.001f)
        assertEquals(-20f, WordmarkMotion.symbolRotation.at(12f), 0.001f)
        assertTrue(WordmarkMotion.pen(12f) < 0f)

        val growth = WordmarkShapes.letters.indices.map { WordmarkMotion.growth(45f, it) }
        assertTrue(growth.first() == 1f && growth.last() == 0f)
        assertTrue(growth.zipWithNext().all { (before, after) -> after <= before })
    }

    @Test
    fun arcsKeepAsManyPointsAsTheRibbonsTheyComeFrom() {
        assertTrue(WordmarkShapes.ribbons.all { it.solid.size == it.arc.size })
    }

    @Test
    fun profileBackdropStaysColouredAndDarkEnoughForWhiteNames() {
        val grey = Color(0xFFDCDCDC)
        val yellow = Color(0xFFDCD21E)
        val tones = profileAuraTones(listOf(grey, yellow))

        assertEquals(3, tones.size)
        assertTrue(tones.all { it.luminance() <= 0.18f })
        assertTrue(tones.first().red > tones.first().blue * 2f)
        assertEquals(3, profileAuraTones(emptyList()).size)
    }

    @Test
    fun choosingAProfilePlaysTheIntroAgain() {
        WordmarkIntro.finish()
        val round = WordmarkIntro.round

        WordmarkIntro.replay()

        assertEquals(0f, WordmarkIntro.frame, 0.001f)
        assertTrue(!WordmarkIntro.finished && WordmarkIntro.round > round)
        assertTrue(WordmarkIntro.afterProfileChoice)
        WordmarkIntro.finish()
    }
}
