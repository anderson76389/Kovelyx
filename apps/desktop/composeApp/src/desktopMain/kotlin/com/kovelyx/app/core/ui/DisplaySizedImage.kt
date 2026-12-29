package com.kovelyx.app.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.layout.LayoutModifier
import androidx.compose.ui.layout.Measurable
import androidx.compose.ui.layout.MeasureResult
import androidx.compose.ui.layout.MeasureScope
import androidx.compose.ui.unit.Constraints
import coil3.ImageLoader
import coil3.asImage
import coil3.decode.DecodeResult
import coil3.decode.Decoder
import coil3.decode.ImageSource
import coil3.fetch.SourceFetchResult
import coil3.request.Options
import coil3.request.maxBitmapSize
import coil3.size.Dimension
import coil3.size.Precision
import coil3.size.Scale
import coil3.size.Size
import coil3.size.SizeResolver
import coil3.size.pxOrElse
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import okio.ByteString.Companion.encodeUtf8
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.FilterMipmap
import org.jetbrains.skia.FilterMode
import org.jetbrains.skia.Image as SkiaImage
import org.jetbrains.skia.MipmapMode

private const val GrowthSettleMs = 250L

/**
 * Asks for an image at the size it is drawn, so that a poster shown 170 px wide does not keep
 * its 500 px original in memory. The first layout decides the size; the image is only loaded
 * again when its place on screen has grown, once the size stops changing.
 */
internal class DisplaySizeResolver(private val maxPx: Int) : SizeResolver, LayoutModifier {
    private val measured = MutableStateFlow<Size?>(null)

    /** Set only once the first size has become too small. */
    var grownSize: Size? by mutableStateOf(null)
        private set

    override suspend fun size(): Size = measured.filterNotNull().first()

    suspend fun followGrowth() {
        var loaded = size()
        measured.filterNotNull().collectLatest { size ->
            if (!size.exceeds(loaded)) return@collectLatest
            delay(GrowthSettleMs)
            loaded = size
            grownSize = size
        }
    }

    override fun MeasureScope.measure(measurable: Measurable, constraints: Constraints): MeasureResult {
        onConstraints(constraints)
        val placeable = measurable.measure(constraints)
        return layout(placeable.width, placeable.height) { placeable.place(0, 0) }
    }

    fun onConstraints(constraints: Constraints) {
        if (constraints.maxWidth == 0 || constraints.maxHeight == 0) return
        val size = if (!constraints.hasBoundedWidth && !constraints.hasBoundedHeight) {
            Size(maxPx, maxPx)
        } else {
            Size(
                width = if (constraints.hasBoundedWidth) capped(constraints.maxWidth) else Dimension.Undefined,
                height = if (constraints.hasBoundedHeight) capped(constraints.maxHeight) else Dimension.Undefined,
            )
        }
        if (measured.value == null) {
            // The first size starts the request at once, inside this layout pass.
            desktopPrefetchScheduler.runAfterPreparation { measured.value = size }
        } else {
            measured.value = size
        }
    }

    private fun capped(px: Int): Dimension = Dimension(px.coerceAtMost(maxPx))

    private fun Size.exceeds(other: Size): Boolean =
        width.pxOrElse { Int.MAX_VALUE } > other.width.pxOrElse { Int.MAX_VALUE } ||
            height.pxOrElse { Int.MAX_VALUE } > other.height.pxOrElse { Int.MAX_VALUE }
}

@Composable
internal fun FollowImageGrowth(resolver: DisplaySizeResolver) {
    LaunchedEffect(resolver) { resolver.followGrowth() }
}

// Coil starts one decode per poster at once. On a small processor a whole row then competes
// with scrolling and holds every full-size original in memory together.
private val posterDecoding = Dispatchers.Default.limitedParallelism(2)

/**
 * Coil's own desktop decoder reduces an image by picking the nearest pixels, which makes posters
 * jagged. This one averages them, so the image can be decoded once, directly at its final size.
 */
internal class SmoothPhotoDecoder(
    private val source: ImageSource,
    private val options: Options,
) : Decoder {
    override suspend fun decode(): DecodeResult {
        val bytes = source.source().use { it.readByteArray() }
        return withContext(posterDecoding) { decodePhoto(bytes, options) }
    }

    class Factory : Decoder.Factory {
        override fun create(result: SourceFetchResult, options: Options, imageLoader: ImageLoader): Decoder? {
            val source = result.source.source()
            val isPhoto = source.rangeEquals(0, JpegHeader) || source.rangeEquals(0, PngHeader) ||
                (source.rangeEquals(0, RiffHeader) && source.rangeEquals(8, WebpHeader))
            return if (isPhoto) SmoothPhotoDecoder(result.source, options) else null
        }
    }

    private companion object {
        val JpegHeader = okio.ByteString.of(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte())
        val PngHeader = okio.ByteString.of(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte())
        val RiffHeader = "RIFF".encodeUtf8()
        val WebpHeader = "WEBP".encodeUtf8()
    }
}

internal fun decodePhoto(bytes: ByteArray, options: Options): DecodeResult {
    val image = SkiaImage.makeFromEncoded(bytes)
    try {
        val multiplier = photoScale(image.width, image.height, options)
        val width = (image.width * multiplier).roundToInt().coerceAtLeast(1)
        val height = (image.height * multiplier).roundToInt().coerceAtLeast(1)

        val bitmap = Bitmap()
        check(bitmap.allocN32Pixels(width, height)) { "Image trop grande : ${width}x$height" }
        val scaled = image.scalePixels(
            bitmap.peekPixels()!!,
            FilterMipmap(FilterMode.LINEAR, MipmapMode.LINEAR),
            false,
        )
        check(scaled) { "Image illisible" }
        // Compose copies a mutable bitmap, and the GPU uploads it again, each time it is recorded.
        bitmap.setImmutable()
        return DecodeResult(
            image = bitmap.asImage(),
            isSampled = width < image.width || height < image.height,
        )
    } finally {
        image.close()
    }
}

private fun photoScale(srcWidth: Int, srcHeight: Int, options: Options): Double {
    val ratios = listOfNotNull(
        (options.size.width as? Dimension.Pixels)?.let { it.px / srcWidth.toDouble() },
        (options.size.height as? Dimension.Pixels)?.let { it.px / srcHeight.toDouble() },
    )
    val wanted = when {
        ratios.isEmpty() -> 1.0
        options.scale == Scale.FILL -> ratios.max()
        else -> ratios.min()
    }
    val largest = minOf(
        options.maxBitmapSize.width.pxOrElse { Int.MAX_VALUE } / srcWidth.toDouble(),
        options.maxBitmapSize.height.pxOrElse { Int.MAX_VALUE } / srcHeight.toDouble(),
    )
    return minOf(if (options.precision == Precision.INEXACT) minOf(wanted, 1.0) else wanted, largest)
}
