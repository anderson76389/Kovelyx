package com.kovelyx.maintenance.ui

import androidx.compose.ui.geometry.Size
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.ScaleFactor

/** Keep at least 90% of a photo or animated frame visible, including on rotation. */
internal object ProfileBackgroundScale : ContentScale {
    override fun computeScaleFactor(srcSize: Size, dstSize: Size): ScaleFactor {
        if (srcSize == Size.Unspecified || dstSize == Size.Unspecified ||
            srcSize.isEmpty() || dstSize.isEmpty()) return ScaleFactor(1f, 1f)
        val horizontal = dstSize.width / srcSize.width
        val vertical = dstSize.height / srcSize.height
        val fit = minOf(horizontal, vertical)
        val cover = maxOf(horizontal, vertical)
        val scale = if (fit >= 0.9f * cover) cover else fit
        return ScaleFactor(scale, scale)
    }
}
