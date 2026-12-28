package com.kovelyx.app.core.ui

import org.jetbrains.skia.AnimationDisposalMode
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.Canvas
import org.jetbrains.skia.Codec
import org.jetbrains.skia.ColorSpace
import org.jetbrains.skia.Image
import org.jetbrains.skia.ImageInfo
import org.jetbrains.skia.Rect
import org.jetbrains.skia.SamplingMode

/**
 * Decodes an animation frame by frame, reusing the frame already held in [buffer].
 *
 * Asking Skia for frame N alone makes it replay every frame N depends on, so the cost
 * grows along the loop and drops back when it restarts. On a slow CPU that showed up as
 * a hitch once per loop. Not thread-safe: one owner coroutine per instance.
 *
 * The codec belongs to the caller and must stay open for as long as this decoder is used.
 */
internal class SequentialGifDecoder(
    private val codec: Codec,
    private val outputWidth: Int,
    private val outputHeight: Int,
) : AutoCloseable {
    // Read once, up front: Skiko returns garbage for a frame Skia has not parsed yet.
    private val frames = codec.framesInfo
    private val buffer = Bitmap().apply {
        allocPixels(ImageInfo.makeN32Premul(codec.width, codec.height, ColorSpace.sRGB))
    }
    // Rotating outputs avoid a native allocation per frame. They are left to Skiko's
    // cleaner because Compose may still hold the last published one.
    private val outputs = arrayOfNulls<Bitmap>(OUTPUT_COUNT)
    private var nextOutput = 0
    private var bufferedFrame = NO_FRAME

    /** Frames decoded without the previous one; exposed to verify the incremental path. */
    internal var fullDecodes = 0
        private set

    fun frame(index: Int): Bitmap {
        decode(index)
        val slot = nextOutput
        nextOutput = (slot + 1) % OUTPUT_COUNT
        val output = outputs[slot] ?: Bitmap().also {
            it.allocPixels(ImageInfo.makeN32Premul(outputWidth, outputHeight, ColorSpace.sRGB))
            check(it.width == outputWidth && it.height == outputHeight) {
                "Impossible d’allouer une image de l’animation."
            }
            outputs[slot] = it
        }
        Image.makeFromBitmap(buffer).use { image ->
            Canvas(output).use { canvas ->
                canvas.clear(0)
                canvas.drawImageRect(
                    image,
                    Rect.makeWH(codec.width.toFloat(), codec.height.toFloat()),
                    Rect.makeWH(outputWidth.toFloat(), outputHeight.toFloat()),
                    SamplingMode.LINEAR,
                    null,
                    true,
                )
            }
        }
        output.notifyPixelsChanged()
        return output
    }

    private fun decode(index: Int) {
        if (bufferedFrame == index) return
        val prior = bufferedFrame
        bufferedFrame = NO_FRAME
        val incremental = canContinueFrom(prior, index) &&
            runCatching { codec.readPixels(buffer, index, prior) }.isSuccess
        if (!incremental) {
            codec.readPixels(buffer, index)
            fullDecodes++
        }
        bufferedFrame = index
    }

    /** Skia's own rules for a usable prior frame. */
    private fun canContinueFrom(prior: Int, index: Int): Boolean {
        if (prior == NO_FRAME || prior >= index) return false
        val required = frames[index].requiredFrame
        return required != NO_FRAME && prior >= required &&
            frames[prior].disposalMethod != AnimationDisposalMode.RESTORE_PREVIOUS
    }

    override fun close() = buffer.close()

    private companion object {
        const val NO_FRAME = -1
        const val OUTPUT_COUNT = 3
    }
}
