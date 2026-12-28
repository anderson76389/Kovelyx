package com.kovelyx.app.core.ui

import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asComposeImageBitmap
import com.kovelyx.cloud.media.MAX_PROFILE_MEDIA_BYTES
import java.nio.file.Files
import java.nio.file.Path
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.Codec
import org.jetbrains.skia.Data

/** One codec and one decode buffer per visible animation; never preload all frames. */
internal class ProfileGifFrames(path: Path, maxSide: Int = 1024) : AutoCloseable {
    private val codec: Codec
    private val decoder: SequentialGifDecoder
    val frameCount: Int

    init {
        require(Files.size(path) in 1..MAX_PROFILE_MEDIA_BYTES.toLong())
        codec = Data.makeFromBytes(Files.readAllBytes(path)).use { Codec.makeFromData(it) }
        try {
            require(codec.width > 0 && codec.height > 0 && codec.width.toLong() * codec.height <= 32_000_000L)
            frameCount = codec.frameCount
            require(frameCount > 0)
            val scale = minOf(1.0, maxSide.toDouble() / maxOf(codec.width, codec.height))
            decoder = SequentialGifDecoder(
                codec = codec,
                outputWidth = (codec.width * scale).toInt().coerceAtLeast(1),
                outputHeight = (codec.height * scale).toInt().coerceAtLeast(1),
            )
        } catch (error: Throwable) {
            codec.close()
            throw error
        }
    }

    fun durationMillis(index: Int): Long = codec.getFrameInfo(index).duration.toLong().let {
        if (it <= 0) 100L else it.coerceAtLeast(20L)
    }

    /** The returned frame stays untouched while the next two are being decoded. */
    fun frame(index: Int): ImageBitmap = frameBitmap(index).asComposeImageBitmap()

    internal fun frameBitmap(index: Int): Bitmap = decoder.frame(index)

    override fun close() { decoder.close(); codec.close() }
}
