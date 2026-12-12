package com.kovelyx.app.core.ui

import coil3.ImageLoader
import coil3.memory.MemoryCache
import java.lang.ref.WeakReference

// Coil retains decoded (uncompressed) poster bitmaps off-heap on desktop.
// Previously 256 MiB of posters could coexist with Skia and video buffers.
// Bound the *image* cache to 96 MiB; never cap the whole JVM or player.
internal const val DesktopImageMemoryCacheBytes = 96L * 1024 * 1024

internal const val PlaybackPosterCacheBytes = 24L * 1024 * 1024

@Volatile private var posterCache = WeakReference<MemoryCache>(null)

// Trim only existing decoded images. Never create a loader for direct playback,
// and let the cache grow normally again when the user returns to the catalogue.
internal fun trimDesktopPostersForPlayback() {
    posterCache.get()?.trimToSize(PlaybackPosterCacheBytes)
}

internal actual val platformProvidesImageLoader: Boolean = false

internal actual fun ImageLoader.Builder.configurePlatformImageLoader(): ImageLoader.Builder {
    return memoryCache {
        MemoryCache.Builder()
            .maxSizeBytes(DesktopImageMemoryCacheBytes)
            .build().also { posterCache = WeakReference(it) }
    }.components {
        add(SkiaGifDecoder.Factory())
    }
}
