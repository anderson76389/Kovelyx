package com.kovelyx.app.core.ui

import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotSame
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.Codec
import org.jetbrains.skia.ColorSpace
import org.jetbrains.skia.Data
import org.jetbrains.skia.ImageInfo

class SequentialGifDecoderTest {
    // 24x16, 12 frames; every frame after the first only stores what changed.
    private val gif = Base64.getDecoder().decode(DELTA_GIF)

    private fun codec(): Codec = Data.makeFromBytes(gif).use { Codec.makeFromData(it) }

    private fun pixels(bitmap: Bitmap): ByteArray? {
        val info = ImageInfo.makeN32Premul(bitmap.width, bitmap.height, ColorSpace.sRGB)
        return bitmap.readPixels(info, bitmap.width * 4, 0, 0)
    }

    @Test fun `each frame is identical to a full decode over two loops`() {
        codec().use { reference ->
            codec().use { codec ->
                SequentialGifDecoder(codec, codec.width, codec.height).use { decoder ->
                    repeat(2 * codec.frameCount) { step ->
                        val index = step % codec.frameCount
                        val expected = Bitmap().apply {
                            allocPixels(ImageInfo.makeN32Premul(reference.width, reference.height, ColorSpace.sRGB))
                        }
                        reference.readPixels(expected, index)
                        assertContentEquals(pixels(expected), pixels(decoder.frame(index)), "frame $index")
                    }
                }
            }
        }
    }

    @Test fun `only the start of each loop is decoded without its previous frame`() {
        codec().use { codec ->
            assertEquals(12, codec.frameCount)
            SequentialGifDecoder(codec, codec.width, codec.height).use { decoder ->
                repeat(3 * codec.frameCount) { decoder.frame(it % codec.frameCount) }
                assertEquals(3, decoder.fullDecodes)
            }
        }
    }

    @Test fun `the published frame is not reused by the next two`() {
        codec().use { codec ->
            SequentialGifDecoder(codec, codec.width, codec.height).use { decoder ->
                val published = decoder.frame(0)
                val before = pixels(published)
                assertNotSame(published, decoder.frame(1))
                assertNotSame(published, decoder.frame(2))
                assertContentEquals(before, pixels(published))
            }
        }
    }

    private companion object {
        const val DELTA_GIF = "R0lGODlhGAAQAIEAAAD/KAAAgAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQECgAAACwAAAAAGAAQAAAIKQABCAxAsKDBgwgFAkDIsKHChhAjSpxIsaLFixgzatzIsaPHjyBDRgwIACH5BAQKAAAALAIAAQADAAMAgQD/KBTrKAAAgAAAAAgHAAMIHDgwIAAh+QQECgAAACwEAAIAAwADAIEA/ygU6ygo1ygAAIAIBwAFCBw4MCAAIfkEBAoAAAAsBgADAAMAAwCCAP8oFOsoKNcoPMMoAACAAAAAAAAAAAAACAcABwgcODAgACH5BAQKAAAALAgABAADAAMAggD/KBTrKCjXKDzDKFCvKAAAgAAAAAAAAAgHAAkIHDgwIAAh+QQECgAAACwKAAUAAwADAIIA/ygU6ygo1yg8wyhQryhkmygAAIAAAAAIBwALCBw4MCAAIfkEBAoAAAAsDAAGAAMAAwCCAP8oFOsoKNcoPMMoUK8oZJsoeIcoAACACAcADQgcODAgACH5BAQKAAAALA4ABwADAAMAgwD/KBTrKCjXKDzDKFCvKGSbKHiHKIxzKAAAgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgHAA8IHDgwIAAh+QQECgAAACwQAAgAAwADAIMA/ygU6ygo1yg8wyhQryhkmyh4hyiMcyigXygAAIAAAAAAAAAAAAAAAAAAAAAAAAAIBwARCBw4MCAAIfkEBAoAAAAsEgAJAAMAAwCDAP8oFOsoKNcoPMMoUK8oZJsoeIcojHMooF8otEsoAACAAAAAAAAAAAAAAAAAAAAACAcAEwgcODAgACH5BAQKAAAALBQACgADAAMAgwD/KBTrKCjXKDzDKFCvKGSbKHiHKIxzKKBfKLRLKMg3KAAAgAAAAAAAAAAAAAAAAAgHABUIHDgwIAAh+QQECgAAACwWAAsAAgADAIMA/ygU6ygo1yg8wyhQryhkmyh4hyiMcyigXyi0SyjINyjcIygAAIAAAAAAAAAAAAAIBgAXCBwYEAA7"
    }
}
