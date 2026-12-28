package com.kovelyx.app.core.ui

import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope

class ScaledBitmapPainterTest {
    private fun ScaledBitmapPainter.render(width: Int, height: Int): Color {
        val target = ImageBitmap(width, height)
        val size = Size(width.toFloat(), height.toFloat())
        CanvasDrawScope().draw(Density(1f), LayoutDirection.Ltr, Canvas(target), size) { draw(size) }
        return target.toPixelMap()[width / 2, height / 2]
    }

    @Test fun `drawing never waits for the resize and shows the image straight away`() {
        val dispatcher = StandardTestDispatcher()
        val source = ImageBitmap(400, 600)
        Canvas(source).drawRect(0f, 0f, 400f, 600f, Paint().apply { color = Color.Red })
        val painter = ScaledBitmapPainter(source, TestScope(dispatcher), EmptyCoroutineContext)

        assertEquals(Color.Red, painter.render(100, 150)) // nothing resized yet
        painter.render(120, 180) // a second size while one is pending queues nothing more
        dispatcher.scheduler.advanceUntilIdle()
        assertEquals(Color.Red, painter.render(100, 150))
    }
}
