package com.kovelyx.app.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.DefaultAlpha
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import coil3.compose.AsyncImage
import coil3.compose.AsyncImagePainter
import com.kovelyx.app.isDesktop
import kotlin.math.roundToInt

/**
 * A still image behind a page, blurred.
 *
 * Desktop repaints the whole window for every frame, so `Modifier.blur` recomputes a full-window
 * blur each time a spinner turns or a list scrolls. Here the blur is computed once per size.
 * [overlay] is painted over the blurred picture, also once; it is redone when [overlayKey] changes.
 * Other platforms ignore it.
 */
@Composable
internal fun BlurredBackdrop(
    model: Any?,
    contentDescription: String?,
    blurRadius: Dp,
    modifier: Modifier = Modifier,
    alignment: Alignment = Alignment.Center,
    contentScale: ContentScale = ContentScale.Crop,
    alpha: Float = DefaultAlpha,
    overlayKey: Any? = null,
    overlay: (DrawScope.() -> Unit)? = null,
    onSuccess: ((Painter) -> Unit)? = null,
) {
    if (!isDesktop) {
        KovelyxAsyncImage(
            model = model,
            contentDescription = contentDescription,
            modifier = modifier.blur(blurRadius),
            alignment = alignment,
            contentScale = contentScale,
            alpha = alpha,
            onSuccess = onSuccess?.let { callback -> { state -> callback(state.painter) } },
        )
        return
    }

    val radiusPx = with(LocalDensity.current) { blurRadius.toPx() }
    val latestOnSuccess = rememberUpdatedState(onSuccess)
    val transform: (AsyncImagePainter.State) -> AsyncImagePainter.State = remember(radiusPx, overlayKey) {
        { state ->
            if (state is AsyncImagePainter.State.Success) {
                state.copy(painter = SoftBlurPainter(state.painter, radiusPx, overlay))
            } else {
                state
            }
        }
    }
    AsyncImage(
        model = model,
        contentDescription = contentDescription,
        modifier = modifier,
        transform = transform,
        onState = { state ->
            if (state is AsyncImagePainter.State.Success) {
                latestOnSuccess.value?.invoke((state.painter as? SoftBlurPainter)?.source ?: state.painter)
            }
        },
        alignment = alignment,
        contentScale = contentScale,
        alpha = alpha,
    )
}

private const val MaxSoftBlurPixels = 1_200_000f

/**
 * Sizes of the successive reductions and enlargements that blur an image: down by halves until a
 * pixel covers about [radiusPx], then back up by doubles. The last one never exceeds [target].
 */
internal fun softBlurSizes(target: IntSize, radiusPx: Float): List<IntSize> {
    var factor = 1
    while (factor * 2 <= radiusPx && target.width / (factor * 2) >= 4 && target.height / (factor * 2) >= 4) factor *= 2
    val factors = generateSequence(factor) { it / 2 }.takeWhile { it >= 1 }.toList()
    return factors
        .map { IntSize((target.width / it).coerceAtLeast(1), (target.height / it).coerceAtLeast(1)) }
        .filterIndexed { index, size -> index == 0 || size.width.toFloat() * size.height <= MaxSoftBlurPixels }
}

/** Draws [source] blurred; the blurred copy is made once for each drawn size. */
internal class SoftBlurPainter(
    val source: Painter,
    private val radiusPx: Float,
    private val overlay: (DrawScope.() -> Unit)? = null,
) : Painter() {
    private var baked: ImageBitmap? = null
    private var bakedFor: IntSize? = null
    private var alpha: Float = DefaultAlpha
    private var colorFilter: ColorFilter? = null

    override val intrinsicSize: Size get() = source.intrinsicSize

    override fun applyAlpha(alpha: Float): Boolean {
        this.alpha = alpha
        return true
    }

    override fun applyColorFilter(colorFilter: ColorFilter?): Boolean {
        this.colorFilter = colorFilter
        return true
    }

    override fun DrawScope.onDraw() {
        val target = IntSize(size.width.roundToInt(), size.height.roundToInt())
        if (target.width <= 0 || target.height <= 0) return
        val bitmap = baked?.takeIf { bakedFor == target } ?: bake(target).also {
            baked = it
            bakedFor = target
        }
        drawImage(
            image = bitmap,
            dstSize = target,
            alpha = alpha,
            colorFilter = colorFilter,
            filterQuality = FilterQuality.Low,
        )
    }

    private fun bake(target: IntSize): ImageBitmap {
        val sizes = softBlurSizes(target, radiusPx)
        // Reduce by halves so that every source pixel counts.
        val smallest = sizes.first()
        var reduced = IntSize(
            smallest.width * reductionStart(target.width, smallest.width),
            smallest.height * reductionStart(target.height, smallest.height),
        )
        var current = render(reduced) { with(source) { draw(size) } }
        while (reduced.width > smallest.width || reduced.height > smallest.height) {
            reduced = IntSize(
                (reduced.width / 2).coerceAtLeast(smallest.width),
                (reduced.height / 2).coerceAtLeast(smallest.height),
            )
            current = resample(current, reduced)
        }
        sizes.drop(1).forEach { current = resample(current, it) }
        overlay?.let { draw ->
            CanvasDrawScope().draw(
                density = Density(1f),
                layoutDirection = LayoutDirection.Ltr,
                canvas = Canvas(current),
                size = Size(current.width.toFloat(), current.height.toFloat()),
                block = draw,
            )
        }
        return current
    }

    /** The source is first drawn at most eight times larger than the smallest step. */
    private fun reductionStart(target: Int, smallest: Int): Int {
        var factor = 1
        while (factor < 8 && smallest * factor * 2 <= target) factor *= 2
        return factor
    }

    private fun resample(from: ImageBitmap, to: IntSize): ImageBitmap = render(to) {
        drawImage(image = from, dstSize = to, filterQuality = FilterQuality.Low)
    }

    private fun render(to: IntSize, block: DrawScope.() -> Unit): ImageBitmap =
        ImageBitmap(to.width, to.height).also { bitmap ->
            CanvasDrawScope().draw(
                density = Density(1f),
                layoutDirection = LayoutDirection.Ltr,
                canvas = Canvas(bitmap),
                size = Size(to.width.toFloat(), to.height.toFloat()),
                block = block,
            )
        }
}
