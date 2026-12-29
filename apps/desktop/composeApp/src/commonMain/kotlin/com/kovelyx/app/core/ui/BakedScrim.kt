package com.kovelyx.app.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntSize
import kotlin.math.roundToInt
import kotlin.math.sqrt

private const val MaxBakedScrimPixels = 1_200_000f

/** Largest size with the same proportions that keeps the bitmap under about 5 MiB. */
internal fun bakedScrimSize(size: IntSize): IntSize {
    val pixels = size.width.toFloat() * size.height
    if (pixels <= MaxBakedScrimPixels) return size
    val scale = sqrt(MaxBakedScrimPixels / pixels)
    return IntSize(
        (size.width * scale).roundToInt().coerceAtLeast(1),
        (size.height * scale).roundToInt().coerceAtLeast(1),
    )
}

/**
 * Draws static gradients once into a bitmap, then only composites that bitmap.
 *
 * Desktop repaints the whole window for every frame. Three stacked full-width gradients cost
 * about 30 ms per frame without a capable GPU, against about 2 ms for one bitmap. [draw] sees
 * the full [size]; the result is stretched if the element is temporarily larger.
 */
@Composable
internal fun Modifier.bakedScrim(size: IntSize, vararg keys: Any?, draw: DrawScope.() -> Unit): Modifier {
    if (size.width <= 0 || size.height <= 0) return this
    val density = LocalDensity.current
    val layoutDirection = LocalLayoutDirection.current
    val scrim = remember(size, density, layoutDirection, *keys) {
        val baked = bakedScrimSize(size)
        val scaleX = baked.width / size.width.toFloat()
        val scaleY = baked.height / size.height.toFloat()
        ImageBitmap(baked.width, baked.height).also { bitmap ->
            val canvas = Canvas(bitmap)
            canvas.scale(scaleX, scaleY)
            CanvasDrawScope().draw(
                density = Density(density.density, density.fontScale),
                layoutDirection = layoutDirection,
                canvas = canvas,
                size = Size(size.width.toFloat(), size.height.toFloat()),
                block = draw,
            )
        }
    }
    return drawBehind {
        val target = IntSize(this.size.width.roundToInt(), this.size.height.roundToInt())
        drawImage(
            image = scrim,
            dstSize = target,
            filterQuality = if (target.width == scrim.width && target.height == scrim.height) {
                FilterQuality.None
            } else {
                FilterQuality.Low
            },
        )
    }
}
