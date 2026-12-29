package com.kovelyx.app.core.ui

import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import coil3.request.Options
import coil3.size.Precision
import coil3.size.Scale
import coil3.size.Size
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.Canvas
import org.jetbrains.skia.Color
import org.jetbrains.skia.EncodedImageFormat
import org.jetbrains.skia.Image
import org.jetbrains.skia.Paint
import org.jetbrains.skia.Rect

class DisplaySizedImageTest {
    private fun png(width: Int, height: Int, draw: (Canvas) -> Unit = { it.clear(Color.RED) }): ByteArray {
        val bitmap = Bitmap().apply { allocN32Pixels(width, height) }
        Canvas(bitmap).use(draw)
        return Image.makeFromBitmap(bitmap.setImmutable()).use { it.encodeToData(EncodedImageFormat.PNG)!!.bytes }
    }

    private fun decode(bytes: ByteArray, size: Size) =
        decodePhoto(bytes, Options(PlatformContext.INSTANCE, size = size, scale = Scale.FILL, precision = Precision.INEXACT))

    @Test fun `a poster only keeps the pixels it shows and is never enlarged`() {
        val poster = png(500, 750)
        val small = decode(poster, Size(170, 255))
        assertEquals(170 to 255, small.image.width to small.image.height)
        assertTrue(small.isSampled)
        val large = decode(poster, Size(900, 1350))
        assertEquals(500 to 750, large.image.width to large.image.height)
    }

    @Test fun `reducing averages the pixels instead of skipping them`() {
        // One black column out of four: skipping pixels would give pure white or pure black.
        val striped = png(400, 400) { canvas ->
            canvas.clear(Color.WHITE)
            Paint().use { paint ->
                paint.color = Color.BLACK
                for (x in 0 until 400 step 4) canvas.drawRect(Rect.makeXYWH(x.toFloat(), 0f, 1f, 400f), paint)
            }
        }
        val image = decode(striped, Size(100, 100)).image as coil3.BitmapImage
        assertTrue(abs(Color.getR(image.bitmap.getColor(50, 50)) - 191) < 12)
    }

    @Test fun `the image is loaded again only when it is shown larger`() {
        val loader = ImageLoader.Builder(PlatformContext.INSTANCE)
            .components { add(SmoothPhotoDecoder.Factory()) }
            .build()
        SingletonImageLoader.setUnsafe(loader)
        var poster by mutableStateOf(png(500, 750))
        val widths = CopyOnWriteArrayList<Int>()
        var width: Dp by mutableStateOf(100.dp)
        val scene = ImageComposeScene(600, 900) {
            KovelyxAsyncImage(
                model = poster,
                contentDescription = null,
                modifier = Modifier.size(width, width * 1.5f),
                contentScale = ContentScale.Crop,
                onSuccess = { widths += it.result.image.width },
            )
        }
        fun settle(until: () -> Boolean) {
            val deadline = System.nanoTime() + 5_000_000_000L
            while (!until() && System.nanoTime() < deadline) {
                scene.render(System.nanoTime()).close()
                Thread.sleep(10)
            }
        }
        try {
            settle { widths.size == 1 }
            assertEquals(listOf(100), widths.toList())
            width = 80.dp
            val quietUntil = System.nanoTime() + 600_000_000L
            settle { System.nanoTime() > quietUntil }
            assertEquals(listOf(100), widths.toList())
            width = 200.dp
            settle { widths.size == 2 }
            assertEquals(listOf(100, 200), widths.toList())
            // Another title in the same place is loaded at the current size.
            poster = png(400, 600)
            settle { widths.size == 3 }
            assertEquals(listOf(100, 200, 200), widths.toList())
        } finally {
            scene.close()
            SingletonImageLoader.reset()
        }
    }
}
