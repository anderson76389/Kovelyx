package com.kovelyx.maintenance.ui

/** Pick a populous colour family, keeping complementary colours from averaging to grey. */
internal fun profilePaletteArgb(pixels: IntArray): Int? {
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
    val best = weights.indices.maxByOrNull { weights[it] } ?: return null
    val weight = weights[best].takeIf { it > 0L } ?: return null
    val peak = maxOf(red[best], green[best], blue[best]) / weight
    // Keep dark art visible, but avoid flashing white behind the profile labels.
    fun channel(sum: Long): Int = if (peak == 0L) 80 else
        ((sum / weight) * peak.coerceIn(100L, 220L) / peak).toInt().coerceIn(0, 255)
    return (0xff shl 24) or (channel(red[best]) shl 16) or
        (channel(green[best]) shl 8) or channel(blue[best])
}
