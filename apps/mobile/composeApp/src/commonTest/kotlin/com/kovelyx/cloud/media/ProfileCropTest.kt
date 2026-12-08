package com.kovelyx.cloud.media

import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails

class ProfileCropTest {
    @Test fun squareAndLandscapeClampedToOriginalPixels() {
        assertEquals(ProfileCropRect(30, 20, 40, 40), ProfileCropSpec(1f, 2f).rect(ProfileCropSize(100, 80)))
        assertEquals(ProfileCropRect(60, 40, 40, 40), ProfileCropSpec(1f, 2f, 1f, 1f).rect(ProfileCropSize(100, 80)))
        assertEquals(ProfileCropRect(0, 0, 160, 90), ProfileCropSpec(16f / 9f).rect(ProfileCropSize(160, 90)))
        assertFails { ProfileCropSpec(Float.NaN).rect(ProfileCropSize(1, 1)) }
    }

    @Test fun lzwRoundTripsAcrossAllPaletteSizesAndDictionaryResets() {
        for (min in 2..8) for (count in listOf(1, 2, 5, 100, 10_000, 100_000)) {
            val random = Random(min + count)
            val pixels = ByteArray(count) { random.nextInt(1 shl min).toByte() }
            assertContentEquals(pixels, GifProfileCrop.decode(GifProfileCrop.encode(pixels, min), min, count))
        }
    }

    @Test fun animatedFixtureKeepsPaletteLoopFrameDelaysAndDisposal() {
        val input = hex("47494638396106000400810000000000ff000000000000000021ff0b4e45545343415045322e30030102000021f90404070000002c000000000600040000080f0001081c082080c1810603102418100021f904050c0003002c040001000200030081000000ff000000ff0000000008060005081c1810003b")
        // Independently checked with Pillow, both decoded frames equal the crop
        // of the original frames; loop=2, durations=70/120ms.
        val expected = hex("47494638396104000400810000000000ff000000000000000021ff0b4e45545343415045322e30030102000021f90404070000002c000000000400040000080d0001080410a0204183030104040021f904050c0003002c030001000100030081000000ff000000ff0000000008050005080c08003b")
        assertContentEquals(expected, GifProfileCrop.crop(input, ProfileCropSpec(1f)))
        assertEquals(ProfileCropSize(4,4), GifProfileCrop.size(expected))
        assertContentEquals(input, GifProfileCrop.crop(input, ProfileCropSpec(1.5f)))
        assertFails { GifProfileCrop.crop(input.copyOf(20), ProfileCropSpec(1f)) }
    }

    @Test fun exifOrientationAndRawRegionAreConsistent() {
        val jpeg = hex("ffd8ffe1002245786966000049492a0008000000010012010300010000000600000000000000ffd9")
        assertEquals(6, jpegProfileOrientation(jpeg))
        assertEquals(1, jpegProfileOrientation(jpeg.copyOf(15)))
        val raw = ProfileCropSize(100, 80)
        val upright = ProfileCropRect(10, 20, 30, 40)
        assertEquals(ProfileCropSize(80, 100), uprightProfileSize(100, 80, 6))
        assertEquals(ProfileCropRect(20, 40, 40, 30), rawProfileCropRect(upright, raw, 6))
        assertEquals(ProfileCropRect(40, 10, 40, 30), rawProfileCropRect(upright, raw, 8))
        for (orientation in 1..8) {
            val size = uprightProfileSize(raw.width, raw.height, orientation)
            val rect = ProfileCropSpec(1f, 2f, -1f, 1f).rect(size)
            val mapped = rawProfileCropRect(rect, raw, orientation)
            assertEquals(rect.width * rect.height, mapped.width * mapped.height)
            kotlin.test.assertTrue(mapped.left >= 0 && mapped.top >= 0 && mapped.right <= raw.width && mapped.bottom <= raw.height)
        }
    }

    private fun hex(value: String) = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
}
