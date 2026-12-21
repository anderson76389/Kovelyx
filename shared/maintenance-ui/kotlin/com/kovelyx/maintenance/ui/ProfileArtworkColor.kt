package com.kovelyx.maintenance.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.compose.runtime.rememberUpdatedState
import kotlinx.coroutines.isActive
import coil3.PlatformContext
import coil3.compose.LocalPlatformContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** Sample once per selection. Never follow the animation clock of a GIF. */
@Composable
internal fun rememberProfileArtworkColor(
    source: String?,
    thumbnail: suspend (PlatformContext, String) -> ImageBitmap?
): Color? {
    val context = LocalPlatformContext.current
    var tone by remember(context, source) { mutableStateOf<Color?>(null) }
    LaunchedEffect(context, source) {
        if (source.isNullOrBlank()) return@LaunchedEffect
        delay(100) // Skip profiles crossed quickly with the remote or mouse.
        tone = try {
            withContext(Dispatchers.Default) {
                val bitmap = thumbnail(context, source) ?: return@withContext null
                if (bitmap.width.toLong() * bitmap.height !in 1L..262144L) return@withContext null
                val pixels = IntArray(bitmap.width * bitmap.height)
                bitmap.readPixels(pixels)
                profilePaletteArgb(pixels)?.let { Color(it) }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null // An unavailable or unreadable image keeps the stored profile colour.
        }
    }
    return tone
}

internal fun Color.profileHex(): String =
    "#" + (toArgb() and 0xffffff).toString(16).padStart(6, '0')

/** The picker can stay open before any active-profile sync is scheduled. */
@Composable
internal fun RefreshProfileMedia(refresh: suspend () -> Unit) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val currentRefresh by rememberUpdatedState(refresh)
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            // No timer in the background. Skip very short visits and avoid overlapping fetches.
            delay(600)
            while (isActive) {
                currentRefresh()
                delay(90_000L)
            }
        }
    }
}
