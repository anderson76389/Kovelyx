package com.kovelyx.maintenance.ui

import kotlin.math.abs

/** Pick a populous colour family, keeping complementary colours from averaging to grey. */
internal fun profilePaletteArgb(pixels: IntArray): Int? = profilePaletteArgb(pixels, 1).firstOrNull()

/** The main colour first, then clearly different ones that fill a real part of the picture. */
internal fun profilePaletteArgb(pixels: IntArray, count: Int): List<Int> {
    val weights = LongArray(65)
    val red = LongArray(65)
    val green = LongArray(65)
    val blue = LongArray(65)
    for (pixel in pixels) {
        val alpha = pixel ushr 24
        if (alpha < 72) continue
        val r = pixel ushr 16 and 255
        val g = pixel ushr 8 and 255
        val b = pixel and 255
        val high = maxOf(r, g, b)
        val chroma = high - minOf(r, g, b)
        val bin = if (chroma < 20) 64 else (r shr 6) * 16 + (g shr 6) * 4 + (b shr 6)
        val weight = alpha.toLong() * (12 + chroma) * (80 + high)
        weights[bin] += weight
        red[bin] += r * weight
        green[bin] += g * weight
        blue[bin] += b * weight
    }
    val order = weights.indices.filter { weights[it] > 0L }.sortedByDescending { weights[it] }
    val palette = mutableListOf<Int>()
    for (bin in order) {
        if (palette.size == count || weights[bin] < weights[order.first()] / 20) break
        val color = paletteColor(red[bin], green[bin], blue[bin], weights[bin])
        if (palette.all { colorDistance(it, color) >= 90 }) palette += color
    }
    return palette
}

private fun colorDistance(a: Int, b: Int): Int =
    listOf(16, 8, 0).sumOf { shift -> abs((a ushr shift and 255) - (b ushr shift and 255)) }

private fun paletteColor(red: Long, green: Long, blue: Long, weight: Long): Int {
    val peak = maxOf(red, green, blue) / weight
    // Keep dark art visible, but avoid flashing white behind the profile labels.
    fun channel(sum: Long): Int = if (peak == 0L) 80 else
        ((sum / weight) * peak.coerceIn(100L, 220L) / peak).toInt().coerceIn(0, 255)
    return (0xff shl 24) or (channel(red) shl 16) or
        (channel(green) shl 8) or channel(blue)
}
