package com.kovelyx.cloud.media

import kotlin.math.roundToInt

internal data class ProfileCropSize(val width: Int, val height: Int) {
    init { require(width > 0 && height > 0 && width.toLong() * height <= 32_000_000L) { "Dimensions non prises en charge (32 mégapixels maximum)." } }
}
internal data class ProfileCropRect(val left: Int, val top: Int, val width: Int, val height: Int) {
    val right get() = left + width
    val bottom get() = top + height
}
internal data class ProfileCropSpec(val ratio: Float, val zoom: Float = 1f, val x: Float = 0f, val y: Float = 0f) {
    fun rect(size: ProfileCropSize): ProfileCropRect {
        require(ratio.isFinite() && ratio in 0.25f..4f && zoom.isFinite() && zoom in 1f..4f && x.isFinite() && y.isFinite())
        val w = minOf(size.width.toFloat(), size.height * ratio)
        val h = w / ratio
        val width = (w / zoom).roundToInt().coerceIn(1, size.width)
        val height = (h / zoom).roundToInt().coerceIn(1, size.height)
        val left = ((size.width - width) * (x.coerceIn(-1f, 1f) + 1f) / 2f).roundToInt()
        val top = ((size.height - height) * (y.coerceIn(-1f, 1f) + 1f) / 2f).roundToInt()
        return ProfileCropRect(left, top, width, height)
    }
}
