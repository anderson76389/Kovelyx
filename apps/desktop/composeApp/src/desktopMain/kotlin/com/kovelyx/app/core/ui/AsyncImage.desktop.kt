package com.kovelyx.app.core.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalWindowInfo
import coil3.compose.AsyncImage
import coil3.compose.AsyncImagePainter
import coil3.compose.LocalPlatformContext
import coil3.compose.useExistingImageAsPlaceholder
import coil3.request.ImageRequest
import coil3.request.NullRequestDataException
import com.kovelyx.app.core.storage.DesktopStorage
import java.net.URI
import java.nio.file.Path
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

// Images are decoded close to their drawn size, where bicubic filtering reads 16 pixels
// instead of 4 without a visible gain. Medium also uses mipmaps when an image is reduced.
private val DefaultFilterQuality = FilterQuality.Medium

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
    val sizeResolver = remember(model, desktopImageScaling, contentScale) {
        val keepsOwnSize = model == null || contentScale == ContentScale.None ||
            (model as? ImageRequest)?.defined?.sizeResolver != null
        if (desktopImageScaling == KovelyxDesktopImageScaling.Disabled || keepsOwnSize) {
            null
        } else {
            DisplaySizeResolver(DesktopPerformance.imageSourceSizePx)
        }
    }
    if (sizeResolver != null) FollowImageGrowth(sizeResolver)
    val grownSize = sizeResolver?.grownSize
    val requestModel = remember(context, model, sizeResolver, grownSize) {
        if (sizeResolver == null || model == null) {
            model
        } else {
            val builder = (model as? ImageRequest)?.newBuilder() ?: ImageRequest.Builder(context).data(model)
            if (grownSize == null) {
                builder.size(sizeResolver)
            } else {
                // Keep showing the current image while the larger one is prepared.
                builder.size(grownSize).useExistingImageAsPlaceholder(true)
            }
            builder.build()
        }
    }
    val transform: (AsyncImagePainter.State) -> AsyncImagePainter.State = remember(placeholder, error, fallback) {
        { state ->
            when (state) {
                is AsyncImagePainter.State.Loading -> {
                    if (state.painter != null) state else placeholder?.let { state.copy(painter = it) } ?: state
                }
                is AsyncImagePainter.State.Error -> {
                    val fallbackPainter = if (state.result.throwable is NullRequestDataException) {
                        fallback ?: error
                    } else {
                        error
                    }
                    fallbackPainter?.let { state.copy(painter = it) } ?: state
                }
                else -> state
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
        modifier = if (sizeResolver != null) modifier.then(sizeResolver) else modifier,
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
