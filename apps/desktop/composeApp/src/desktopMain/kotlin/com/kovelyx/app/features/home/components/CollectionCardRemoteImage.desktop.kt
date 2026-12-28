package com.kovelyx.app.features.home.components

import androidx.compose.foundation.Image
import androidx.compose.foundation.hoverable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asComposeImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalWindowInfo
import coil3.compose.LocalPlatformContext
import coil3.request.ImageRequest
import com.kovelyx.app.core.storage.DesktopStorage
import com.kovelyx.app.core.ui.KovelyxAsyncImage as AsyncImage
import com.kovelyx.app.core.ui.SequentialGifDecoder
import io.ktor.client.HttpClient
import io.ktor.client.call.body
import io.ktor.client.engine.cio.CIO
import io.ktor.client.request.get
import io.ktor.client.request.header
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.jetbrains.skia.Codec
import org.jetbrains.skia.Data

private const val MAX_FRAME_DIMENSION = 512
private const val MIN_FRAME_DELAY_MS = 16L

// How many decoded gif bytes we're willing to keep on disk between app runs.
private const val MAX_DISK_CACHE_FILES = 200

private val desktopGifHttpClient by lazy {
    HttpClient(CIO) {
        followRedirects = true
        engine {
            requestTimeout = 15_000
        }
    }
}

private val downloadSemaphore = Semaphore(4)

// Disk-persisted cache of raw gif bytes, so a gif that was ever hovered doesn't need to hit
// the network again on the next app launch - only the very first hover ever pays network cost.
private val gifDiskCacheDir: Path by lazy {
    DesktopStorage.cacheDir.resolve("gif-cache").also {
        runCatching { Files.createDirectories(it) }
    }
}

private fun gifDiskCacheFile(url: String): Path {
    val hash = MessageDigest.getInstance("SHA-256")
        .digest(url.toByteArray(Charsets.UTF_8))
        .joinToString("") { "%02x".format(it) }
    return gifDiskCacheDir.resolve("$hash.gif")
}

private fun readGifDiskCache(url: String): ByteArray? {
    val file = gifDiskCacheFile(url)
    return runCatching {
        if (Files.exists(file)) Files.readAllBytes(file) else null
    }.getOrNull()
}

private fun writeGifDiskCache(url: String, bytes: ByteArray) {
    runCatching {
        val target = gifDiskCacheFile(url)
        Files.createDirectories(target.parent)
        val pending = Files.createTempFile(target.parent, target.fileName.toString(), ".part")
        try {
            Files.write(pending, bytes)
            runCatching {
                Files.move(pending, target, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            }.getOrElse {
                Files.move(pending, target, StandardCopyOption.REPLACE_EXISTING)
            }
        } finally {
            Files.deleteIfExists(pending)
        }
        trimGifDiskCache()
    }
}

// Best-effort LRU trim so the cache folder doesn't grow unbounded over many app sessions.
private fun trimGifDiskCache() {
    runCatching {
        val files = Files.list(gifDiskCacheDir).use { it.toList() }
        if (files.size <= MAX_DISK_CACHE_FILES) return
        files
            .sortedBy { runCatching { Files.getLastModifiedTime(it) }.getOrNull() }
            .take(files.size - MAX_DISK_CACHE_FILES)
            .forEach { runCatching { Files.deleteIfExists(it) } }
    }
}

/** Compressed animation shared between cards; each animating card opens its own codec. */
private class AnimatedGif(
    val data: Data,
    val frameDelaysMs: List<Long>,
    val targetWidth: Int,
    val targetHeight: Int,
)

// LRU cache of compressed GIFs (max 15). Entries are never closed here: a card may still
// be decoding an evicted one, and Skiko frees the data once nothing references it.
private val animatedGifCache = object : LinkedHashMap<String, AnimatedGif?>(16, 0.75f, true) {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, AnimatedGif?>?): Boolean = size > 15
}

// Long-lived scope for background prefetch/decode work that should survive a single card's
// composition (e.g. the card scrolls off-screen right after a prefetch was kicked off).
private val gifLoaderScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

// Tracks in-flight loads so two composables hovering/prefetching the same url concurrently
// share one download+decode instead of racing two network requests.
private val inFlightGifLoads = mutableMapOf<String, Deferred<AnimatedGif?>>()

private suspend fun loadAnimatedGif(url: String): AnimatedGif? {
    synchronized(animatedGifCache) {
        if (animatedGifCache.containsKey(url)) {
            return animatedGifCache[url]
        }
    }

    val deferred = synchronized(inFlightGifLoads) {
        inFlightGifLoads.getOrPut(url) {
            gifLoaderScope.async { downloadSemaphore.withPermit { openAnimatedGif(url) } }
        }
    }

    val holder = try {
        deferred.await()
    } finally {
        synchronized(inFlightGifLoads) {
            if (inFlightGifLoads[url] === deferred) inFlightGifLoads.remove(url)
        }
    }

    synchronized(animatedGifCache) {
        animatedGifCache[url] = holder
    }
    return holder
}

private suspend fun openAnimatedGif(url: String): AnimatedGif? {
    return try {
        // Disk cache first - avoids a network round-trip on every fresh app launch.
        val bytes = readGifDiskCache(url) ?: run {
            val downloaded = desktopGifHttpClient.get(url) {
                header(
                    "User-Agent",
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
                )
            }.body<ByteArray>()
            writeGifDiskCache(url, downloaded)
            downloaded
        }

        val data = Data.makeFromBytes(bytes)
        Codec.makeFromData(data).use { codec ->
            val count = codec.frameCount
            if (count <= 1) return null
            val w = codec.width
            val h = codec.height
            if (w <= 0 || h <= 0) return null

            val scale = if (w > MAX_FRAME_DIMENSION || h > MAX_FRAME_DIMENSION) {
                minOf(MAX_FRAME_DIMENSION.toFloat() / w, MAX_FRAME_DIMENSION.toFloat() / h)
            } else 1f

            val tw = (w * scale).toInt().coerceAtLeast(1)
            val th = (h * scale).toInt().coerceAtLeast(1)

            val delays = List(count) { i ->
                val duration = codec.getFrameInfo(i).duration
                if (duration > 0) duration.toLong() else 100L
            }
            AnimatedGif(data, delays, tw, th)
        }
    } catch (_: Exception) {
        null
    }
}

@Composable
internal actual fun CollectionCardRemoteImage(
    imageUrl: String,
    staticImageUrl: String?,
    contentDescription: String,
    modifier: Modifier,
    contentScale: ContentScale,
    animateIfPossible: Boolean,
) {
    val hoverInteractionSource = remember { MutableInteractionSource() }
    val isHovered by hoverInteractionSource.collectIsHoveredAsState()

    val shouldAnimate = animateIfPossible && (isHovered || staticImageUrl.isNullOrBlank())

    var composeBitmap by remember(imageUrl) { mutableStateOf<ImageBitmap?>(null) }

    // Avoid downloading every animated preview while scrolling. The first hover
    // loads it; subsequent hovers reuse the memory/disk cache.

    if (shouldAnimate) {
        // Like the profile GIFs: keep one still frame while the window is in the background.
        val isWindowFocused = LocalWindowInfo.current.isWindowFocused

        LaunchedEffect(imageUrl, isWindowFocused) {
            val gif = loadAnimatedGif(imageUrl) ?: return@LaunchedEffect
            try {
                // Decoding on the UI thread froze the whole window on slow processors.
                withContext(Dispatchers.Default) {
                    Codec.makeFromData(gif.data).use { codec ->
                        SequentialGifDecoder(codec, gif.targetWidth, gif.targetHeight).use { decoder ->
                            var index = 0
                            while (true) {
                                val startedAt = System.nanoTime()
                                val frame = decoder.frame(index).asComposeImageBitmap()
                                withContext(Dispatchers.Main) { composeBitmap = frame }
                                if (!isWindowFocused) break
                                val spentMs = (System.nanoTime() - startedAt) / 1_000_000L
                                delay((gif.frameDelaysMs[index] - spentMs).coerceAtLeast(MIN_FRAME_DELAY_MS))
                                index = (index + 1) % gif.frameDelaysMs.size
                            }
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Keep the still cover when an animation cannot be decoded.
            }
        }
    } else {
        composeBitmap = null
    }

    val context = LocalPlatformContext.current
    val displayImageUrl = if (animateIfPossible) {
        staticImageUrl?.takeIf { it.isNotBlank() } ?: imageUrl
    } else {
        imageUrl
    }
    val request = remember(context, displayImageUrl) {
        ImageRequest.Builder(context)
            .data(displayImageUrl)
            .memoryCacheKey("home-collection:$displayImageUrl")
            .diskCacheKey(displayImageUrl)
            .build()
    }

    Box(modifier = modifier.hoverable(hoverInteractionSource)) {
        // Stacked Base Layer: uses KovelyxAsyncImage with desktop high-quality anti-aliased scaling
        AsyncImage(
            model = request,
            contentDescription = contentDescription,
            modifier = Modifier.matchParentSize(),
            contentScale = contentScale,
            filterQuality = FilterQuality.High,
        )

        val animatedFrame = composeBitmap
        if (animatedFrame != null) {
            Image(
                bitmap = animatedFrame,
                contentDescription = contentDescription,
                modifier = Modifier.matchParentSize(),
                contentScale = contentScale,
                filterQuality = FilterQuality.High,
            )
        }
    }
}
