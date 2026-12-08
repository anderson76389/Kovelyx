package com.kovelyx.cloud.media

import kotlin.math.roundToInt

internal data class CropSize(val width: Int, val height: Int) {
    init { require(width > 0 && height > 0 && width.toLong() * height <= 32_000_000L) }
}
internal data class CropRect(val left: Int, val top: Int, val width: Int, val height: Int)

internal fun profileCropRect(size: CropSize, ratio: Float, zoom: Float, horizontal: Float, vertical: Float): CropRect {
    require(ratio.isFinite() && ratio in 0.4f..3f && zoom.isFinite() && zoom in 1f..4f)
    require(horizontal.isFinite() && vertical.isFinite())
    val baseW = minOf(size.width.toFloat(), size.height * ratio)
    val baseH = baseW / ratio
    val w = (baseW / zoom).roundToInt().coerceIn(1, size.width)
    val h = (baseH / zoom).roundToInt().coerceIn(1, size.height)
    return CropRect(((size.width-w)*horizontal.coerceIn(0f,1f)).roundToInt(),
        ((size.height-h)*vertical.coerceIn(0f,1f)).roundToInt(),w,h)
}
