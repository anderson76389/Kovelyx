package com.kovelyx.maintenance.ui

import androidx.compose.ui.geometry.Size
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class ProfileBackgroundScaleTest {
    @Test fun handlesPortraitLandscapeFoldableAndSquareWithoutStretching() {
        val sizes = listOf(Size(1920f,1080f), Size(1080f,2400f), Size(2100f,2070f),
            Size(640f,480f), Size(256f,256f), Size(2560f,1080f))
        for (src in sizes) for (dst in sizes) {
            val scale = ProfileBackgroundScale.computeScaleFactor(src, dst)
            assertEquals(scale.scaleX, scale.scaleY)
            val x = src.width * scale.scaleX / dst.width
            val y = src.height * scale.scaleY / dst.height
            assertTrue(maxOf(x, y) <= 1f / 0.9f + 0.0001f)
            assertTrue(kotlin.math.abs(x - 1f) < 0.0001f || kotlin.math.abs(y - 1f) < 0.0001f)
        }
    }

    @Test fun nearMatchingRatiosCoverAndVerticalFramesFitOnTelevision() {
        val tv = Size(1920f, 1080f)
        assertEquals(1f, ProfileBackgroundScale.computeScaleFactor(Size(1920f, 1120f), tv).scaleX)
        assertEquals(0.5625f, ProfileBackgroundScale.computeScaleFactor(Size(1080f, 1920f), tv).scaleY)
        assertEquals(1f, ProfileBackgroundScale.computeScaleFactor(Size.Zero, tv).scaleX)
        assertEquals(1f, ProfileBackgroundScale.computeScaleFactor(Size.Unspecified, tv).scaleY)
    }
}
