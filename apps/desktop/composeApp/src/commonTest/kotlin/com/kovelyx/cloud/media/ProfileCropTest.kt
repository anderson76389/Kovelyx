package com.kovelyx.cloud.media

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertContentEquals

class ProfileCropTest {
    @Test fun avatarCropIsSquareAndCentered() {
        assertEquals(CropRect(400,0,1200,1200),profileCropRect(CropSize(2000,1200),1f,1f,.5f,.5f))
        assertEquals(CropRect(1700,900,300,300),profileCropRect(CropSize(2000,1200),1f,4f,1f,1f))
    }
    @Test fun cropRejectsInvalidInputs() {
        assertFails { profileCropRect(CropSize(100,100),1f,Float.NaN,.5f,.5f) }
        assertFails { CropSize(100000,100000) }
    }
    @Test fun gifRejectsInvalidData() {
        assertFails { ProfileGifCrop.crop(ByteArray(20),CropRect(0,0,1,1)) }
    }
    @Test fun actualGifCropChangesCanvasAndKeepsSource() {
        // Two independent 2x2 palette frames (red, green) with different delays.
        val source = "47494638396102000200800000ff000000ff0021ff0b4e45545343415045322e30030100000021f90404050000002c000000000200020000020284510021f90404090000002c00000000020002000002028c53003b"
            .chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val before = source.copyOf()
        val result = ProfileGifCrop.crop(source,CropRect(1,0,1,2))
        assertContentEquals(before,source)
        assertEquals(CropSize(1,2),ProfileGifCrop.size(result))
        val delays = result.indices.filter { i -> i+7<result.size && result[i]==0x21.toByte() && result[i+1]==0xf9.toByte() }
            .map { result[it+4].toInt() and 255 }
        assertEquals(listOf(5,9),delays)
    }
}
