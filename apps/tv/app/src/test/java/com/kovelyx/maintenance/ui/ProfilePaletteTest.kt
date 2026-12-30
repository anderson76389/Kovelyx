package com.kovelyx.maintenance.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ProfilePaletteTest {
    @Test fun ignoresInvisiblePixelsAndFindsTheSubjectOnDarkBackgrounds() {
        val red = 0xffc81e1e.toInt()
        val art = IntArray(100) { if (it < 12) red else 0xff070707.toInt() }
        assertEquals(red, profilePaletteArgb(art + IntArray(300) { 0x000000ff }))
        assertNull(profilePaletteArgb(IntArray(10)))
    }

    @Test fun avatarChangesAndNeutralImagesProduceDifferentTones() {
        assertEquals(0xff00c800.toInt(), profilePaletteArgb(intArrayOf(0xff00c800.toInt())))
        assertEquals(0xffdcdcdc.toInt(), profilePaletteArgb(intArrayOf(-1)))
        assertEquals(0xff0000dc.toInt(), profilePaletteArgb(IntArray(65536) { 0xff0000ff.toInt() }))
    }

    @Test fun severalColoursAreClearlyDifferentAndStartWithTheMainOne() {
        val blue = IntArray(60) { 0xff1e3cc8.toInt() }
        val nearlyBlue = IntArray(30) { 0xff1e46be.toInt() }
        val orange = IntArray(20) { 0xffdc821e.toInt() }
        val palette = profilePaletteArgb(blue + nearlyBlue + orange, 3)
        assertEquals(2, palette.size)
        assertEquals(profilePaletteArgb(blue + nearlyBlue + orange), palette.first())
        assertEquals(orange.first(), palette.last())
    }
}
