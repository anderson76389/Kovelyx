package com.kovelyx.maintenance.ui

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class AnimatedWordmarkTest {
    @Test
    fun introEndsOnTheStaticLogo() {
        val end = wordmarkFrame(WordmarkIntroMillis.toFloat())

        assertEquals(1f, end.markAlpha, 0.001f)
        assertEquals(1f, end.markScale, 0.001f)
        assertEquals(0f, end.markOffset, 0.001f)
        assertEquals(1f, end.nameReveal, 0.001f)
    }

    @Test
    fun symbolComesFirstThenUncoversTheName() {
        assertEquals(0f, wordmarkFrame(0f).markAlpha, 0.001f)

        val centred = wordmarkFrame(380f)
        assertEquals(1f, centred.markAlpha, 0.001f)
        assertEquals(0f, centred.nameReveal, 0.001f)
        assertTrue(centred.markOffset > 0.2f)

        val frames = (0..WordmarkIntroMillis step 10).map { wordmarkFrame(it.toFloat()) }
        frames.zipWithNext { before, after ->
            assertTrue(after.markOffset <= before.markOffset + 0.001f)
            assertTrue(after.nameReveal >= before.nameReveal - 0.001f)
        }
    }
}
