package com.kovelyx.app.core.ui

import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import com.kovelyx.app.features.home.components.heroLayerPages
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class StaticBackdropTest {
    private class HalfWhite : Painter() {
        var draws = 0
        override val intrinsicSize = Size(800f, 400f)
        override fun DrawScope.onDraw() {
            draws++
            drawRect(Color.Black)
            drawRect(Color.White, size = Size(size.width / 2, size.height))
        }
    }

    private fun Painter.render(width: Int, height: Int): ImageBitmap = ImageBitmap(width, height).also {
        val size = Size(width.toFloat(), height.toFloat())
        CanvasDrawScope().draw(Density(1f), LayoutDirection.Ltr, Canvas(it), size) { draw(size) }
    }

    @Test fun `the blur is computed once per size`() {
        val source = HalfWhite()
        val painter = SoftBlurPainter(source, 40f)
        repeat(5) { painter.render(800, 400) }
        assertEquals(1, source.draws)
        painter.render(640, 320)
        assertEquals(2, source.draws)
    }

    @Test fun `an edge becomes a smooth slope and flat areas keep their color`() {
        val pixels = SoftBlurPainter(HalfWhite(), 40f).render(800, 400).toPixelMap()
        assertTrue(pixels[20, 200].red > 0.97f)
        assertTrue(pixels[780, 200].red < 0.03f)
        assertTrue(abs(pixels[400, 200].red - 0.5f) < 0.12f)
        for (x in 1 until 800) assertTrue(abs(pixels[x, 200].red - pixels[x - 1, 200].red) < 0.08f)
    }

    @Test fun `large windows keep small bitmaps`() {
        val screen = IntSize(3840, 2160)
        assertTrue(softBlurSizes(screen, 60f).all { it.width.toLong() * it.height <= 1_200_000L })
        val scrim = bakedScrimSize(screen)
        assertTrue(scrim.width.toLong() * scrim.height <= 1_201_000L)
        assertEquals(IntSize(1366, 640), bakedScrimSize(IntSize(1366, 640)))
    }

    @Test fun `the hero only builds the slides it shows`() {
        assertEquals(listOf(5), heroLayerPages(5, 100, includeNeighbors = false))
        assertEquals(listOf(6, 5), heroLayerPages(5, 100, includeNeighbors = false, preloadNext = true))
        // Halfway through 5 -> 6, the current page is already 6.
        assertEquals(listOf(5, 6), heroLayerPages(6, 100, includeNeighbors = false, animatedPages = 5 to 6))
        assertEquals(listOf(4, 6, 5), heroLayerPages(5, 100, includeNeighbors = true))
        assertEquals(listOf(0), heroLayerPages(0, 1, includeNeighbors = true))
    }
}
