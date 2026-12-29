package com.kovelyx.app.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.DefaultAlpha
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asComposeImageBitmap
import androidx.compose.ui.graphics.asSkiaBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import coil3.BitmapImage
import coil3.Image
import coil3.PlatformContext
import coil3.compose.AsyncImage
import coil3.compose.AsyncImagePainter
import coil3.compose.LocalPlatformContext
import coil3.request.ImageRequest
import coil3.request.NullRequestDataException
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.FilterMipmap
import org.jetbrains.skia.FilterMode
import org.jetbrains.skia.Image as SkiaImage
import org.jetbrains.skia.MipmapMode
import kotlin.math.max
import kotlin.math.roundToInt
import com.kovelyx.app.core.storage.DesktopStorage
import java.net.URI
import java.nio.file.Path
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val MinCustomDownscaleRatio = 1.08f
// Images are decoded close to their drawn size, where bicubic filtering reads 16 pixels
// instead of 4 without a visible gain. Medium also uses mipmaps when an image is reduced.
private val DefaultFilterQuality = FilterQuality.Medium
private const val MaxScaledBitmapPixels = 1_250_000L

private val IsWindowsDesktop: Boolean =
    System.getProperty("os.name")
        ?.startsWith("Windows", ignoreCase = true)
        ?: false

// Resizing a poster takes 10 ms or more, too long for the UI thread. Two workers leave the
// other cores to rendering and playback.
private val posterScalingScope =
    CoroutineScope(SupervisorJob() + Dispatchers.Default.limitedParallelism(2))

@Composable
internal actual fun KovelyxAsyncImage(
    model: Any?,
    contentDescription: String?,
    modifier: Modifier,
    placeholder: Painter?,
    error: Painter?,
    fallback: Painter?,
    onLoading: ((AsyncImagePainter.State.Loading) -> Unit)?,
    onSuccess: ((AsyncImagePainter.State.Success) -> Unit)?,
    onError: ((AsyncImagePainter.State.Error) -> Unit)?,
    alignment: Alignment,
    contentScale: ContentScale,
    alpha: Float,
    colorFilter: ColorFilter?,
    filterQuality: FilterQuality?,
    clipToBounds: Boolean,
    desktopImageScaling: KovelyxDesktopImageScaling,
) {
    val gifPath = remember(model) {
        val data = if (model is ImageRequest) model.data else model
        runCatching {
            val uri = URI(data as? String ?: return@runCatching null)
            if (!uri.scheme.equals("file", true)) return@runCatching null
            val path = Path.of(uri).toRealPath()
            val root = DesktopStorage.rootDir.toRealPath()
            path.takeIf { it.startsWith(root.resolve("profile-media")) || it.startsWith(root.resolve("cloud-profile-media")) }
                ?.takeIf { it.fileName.toString().endsWith(".gif", true) }
        }.getOrNull()
    }
    var gifFrame by remember(gifPath) { mutableStateOf<ImageBitmap?>(null) }
    val animateProfileImage = LocalWindowInfo.current.isWindowFocused
    LaunchedEffect(gifPath, animateProfileImage) {
        if (gifPath != null) {
            try {
                withContext(Dispatchers.IO) {
                    ProfileGifFrames(gifPath).use { frames ->
                        var index = 0
                        while (true) {
                            val frame = frames.frame(index)
                            withContext(Dispatchers.Main) { gifFrame = frame }
                            // An unfocused/minimized app keeps one still frame and releases the codec.
                            if (!animateProfileImage) break
                            delay(frames.durationMillis(index))
                            index = (index + 1) % frames.frameCount
                        }
                    }
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { /* Keep Coil's normal fallback for unreadable files. */ }
        }
    }
    val animatedFrame = gifFrame
    if (animatedFrame != null) {
        androidx.compose.foundation.Image(
            bitmap = animatedFrame, contentDescription = contentDescription, modifier = modifier,
            alignment = alignment, contentScale = contentScale, alpha = alpha,
            colorFilter = colorFilter, filterQuality = filterQuality ?: DefaultFilterQuality,
        )
        return
    }
    val context = LocalPlatformContext.current
    val effectiveDesktopImageScaling = remember(desktopImageScaling) {
        if (IsWindowsDesktop) desktopImageScaling else KovelyxDesktopImageScaling.Disabled
    }
    val requestModel = remember(context, model, effectiveDesktopImageScaling) {
        val source = if (DesktopPerformance.lowPower && model is String) lowPowerBackdropUrl(model) else model
        if (effectiveDesktopImageScaling == KovelyxDesktopImageScaling.Disabled) {
            source
        } else {
            source.withDesktopHighQualitySize(context)
        }
    }
    val transform: (AsyncImagePainter.State) -> AsyncImagePainter.State = remember(
        placeholder,
        error,
        fallback,
        effectiveDesktopImageScaling,
    ) {
        { state ->
            when (state) {
                is AsyncImagePainter.State.Loading -> {
                    placeholder?.let { state.copy(painter = it) } ?: state
                }
                is AsyncImagePainter.State.Success -> {
                    state.result.image.toScaledBitmapPainter(effectiveDesktopImageScaling)
                        ?.let { state.copy(painter = it) }
                        ?: state
                }
                is AsyncImagePainter.State.Error -> {
                    val fallbackPainter = if (state.result.throwable is NullRequestDataException) {
                        fallback ?: error
                    } else {
                        error
                    }
                    fallbackPainter?.let { state.copy(painter = it) } ?: state
                }
                AsyncImagePainter.State.Empty -> state
            }
        }
    }
    val onState: ((AsyncImagePainter.State) -> Unit)? = remember(onLoading, onSuccess, onError) {
        if (onLoading == null && onSuccess == null && onError == null) {
            null
        } else {
            { state ->
                when (state) {
                    is AsyncImagePainter.State.Loading -> onLoading?.invoke(state)
                    is AsyncImagePainter.State.Success -> onSuccess?.invoke(state)
                    is AsyncImagePainter.State.Error -> onError?.invoke(state)
                    AsyncImagePainter.State.Empty -> Unit
                }
            }
        }
    }

    AsyncImage(
        model = requestModel,
        contentDescription = contentDescription,
        modifier = modifier,
        transform = transform,
        onState = onState,
        alignment = alignment,
        contentScale = contentScale,
        alpha = alpha,
        colorFilter = colorFilter,
        filterQuality = filterQuality ?: DefaultFilterQuality,
        clipToBounds = clipToBounds,
    )
}

private fun Any?.withDesktopHighQualitySize(context: PlatformContext): Any? {
    if (this == null) return null

    return if (this is ImageRequest) {
        newBuilder()
            .size(DesktopPerformance.imageSourceSizePx)
            .build()
    } else {
        ImageRequest.Builder(context)
            .data(this)
            .size(DesktopPerformance.imageSourceSizePx)
            .build()
    }
}

private fun Image.toScaledBitmapPainter(desktopImageScaling: KovelyxDesktopImageScaling): Painter? {
    if (desktopImageScaling == KovelyxDesktopImageScaling.Disabled) return null

    return (this as? BitmapImage)
        ?.bitmap
        ?.asComposeImageBitmap()
        ?.let { imageBitmap -> ScaledBitmapPainter(imageBitmap) }
}

internal class ScaledBitmapPainter(
    private val image: ImageBitmap,
    private val scope: CoroutineScope = posterScalingScope,
    private val publishOn: CoroutineContext = Dispatchers.Main,
) : Painter() {
    private class Scaled(val size: IntSize, val bitmap: ImageBitmap)

    // Read while drawing, so publishing a new size redraws the image by itself.
    private var scaled by mutableStateOf<Scaled?>(null)
    // Only touched from the UI thread.
    private var pendingSize: IntSize? = null
    private var failedSize: IntSize? = null
    private var alpha: Float = DefaultAlpha
    private var colorFilter: ColorFilter? = null

    override val intrinsicSize: Size =
        Size(image.width.toFloat(), image.height.toFloat())

    override fun DrawScope.onDraw() {
        val drawSize = IntSize(
            width = size.width.roundToInt().coerceAtLeast(1),
            height = size.height.roundToInt().coerceAtLeast(1),
        )
        if (!shouldUseScaledBitmap(drawSize)) {
            drawSource(drawSize)
            return
        }

        val cacheSize = drawSize.cacheSize()
        if (cacheSize.pixelCount() > MaxScaledBitmapPixels) {
            drawSource(drawSize)
            return
        }

        val current = scaled
        if (current?.size != cacheSize) requestScaledBitmap(cacheSize)
        if (current == null) {
            // Until the resized copy is ready, let the GPU reduce the source with mipmaps.
            drawSource(drawSize, FilterQuality.Medium)
            return
        }

        drawImage(
            image = current.bitmap,
            srcOffset = IntOffset.Zero,
            srcSize = current.size,
            dstOffset = IntOffset.Zero,
            dstSize = drawSize,
            alpha = alpha,
            colorFilter = colorFilter,
            filterQuality = if (current.size == drawSize) FilterQuality.None else FilterQuality.Medium,
        )
    }

    override fun applyAlpha(alpha: Float): Boolean {
        this.alpha = alpha
        return true
    }

    override fun applyColorFilter(colorFilter: ColorFilter?): Boolean {
        this.colorFilter = colorFilter
        return true
    }

    /** One resize at a time: during a size animation, only the latest size is requested next. */
    private fun requestScaledBitmap(size: IntSize) {
        if (pendingSize != null || failedSize == size) return
        pendingSize = size
        scope.launch {
            val result = runCatching { image.scale(size.width, size.height) }.getOrNull()
            withContext(publishOn) {
                pendingSize = null
                if (result != null) scaled = Scaled(size, result) else failedSize = size
            }
        }
    }

    private fun DrawScope.drawSource(drawSize: IntSize, quality: FilterQuality = DefaultFilterQuality) {
        drawImage(
            image = image,
            srcOffset = IntOffset.Zero,
            srcSize = IntSize(image.width, image.height),
            dstOffset = IntOffset.Zero,
            dstSize = drawSize,
            alpha = alpha,
            colorFilter = colorFilter,
            filterQuality = quality,
        )
    }

    private fun shouldUseScaledBitmap(drawSize: IntSize): Boolean {
        if (drawSize.pixelCount() > MaxScaledBitmapPixels) return false

        val widthScale = image.width.toFloat() / drawSize.width.toFloat()
        val heightScale = image.height.toFloat() / drawSize.height.toFloat()
        return max(widthScale, heightScale) >= MinCustomDownscaleRatio
    }

    private fun IntSize.cacheSize(): IntSize {
        val quantum = cacheQuantum()
        return IntSize(
            width = width.roundUpTo(quantum),
            height = height.roundUpTo(quantum),
        )
    }

    private fun IntSize.cacheQuantum(): Int {
        val longestSide = max(width, height)
        return when {
            longestSide >= 1200 -> 16
            longestSide >= 600 -> 8
            longestSide >= 200 -> 4
            else -> 2
        }
    }

    private fun Int.roundUpTo(quantum: Int): Int =
        ((this + quantum - 1) / quantum) * quantum

    private fun IntSize.pixelCount(): Long =
        width.toLong() * height.toLong()

    private fun ImageBitmap.scale(width: Int, height: Int): ImageBitmap {
        val image = SkiaImage.makeFromBitmap(asSkiaBitmap())
        return try {
            image.scale(width, height)
        } finally {
            image.close()
        }
    }

    private fun SkiaImage.scale(width: Int, height: Int): ImageBitmap {
        val bitmap = Bitmap()
        bitmap.allocN32Pixels(width, height)
        scalePixels(
            bitmap.peekPixels()!!,
            FilterMipmap(FilterMode.LINEAR, MipmapMode.LINEAR),
            false,
        )
        // Compose copies a mutable bitmap, and the GPU uploads it again, each time it is recorded.
        bitmap.setImmutable()
        return bitmap.asComposeImageBitmap()
    }
}
