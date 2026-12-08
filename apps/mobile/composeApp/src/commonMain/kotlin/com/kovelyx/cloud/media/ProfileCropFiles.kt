package com.kovelyx.cloud.media

import androidx.compose.runtime.Composable

internal interface ProfileCropFiles {
    fun isManaged(uri: String): Boolean
    suspend fun dimensions(uri: String): CropSize
    suspend fun crop(uri: String, rect: CropRect): String
}

@Composable
internal expect fun rememberProfileCropFiles(): ProfileCropFiles?

internal fun checkCropBounds(size: CropSize, rect: CropRect) {
    require(rect.left >= 0 && rect.top >= 0 && rect.width > 0 && rect.height > 0 &&
        rect.left.toLong() + rect.width <= size.width && rect.top.toLong() + rect.height <= size.height)
}

/** Do not silently flatten other animated image formats. */
internal fun checkStaticCropFormat(data: ByteArray) {
    require(data.size in 12..MAX_PROFILE_MEDIA_BYTES)
    val mime = profileOriginalMime(data.copyOfRange(0,12))
    require(mime in setOf("image/jpeg", "image/png", "image/webp")) { "Format non pris en charge." }
    if (mime == "image/webp" && data.size >= 21 &&
        data.copyOfRange(12,16).decodeToString() == "VP8X") {
        require(data[20].toInt() and 2 == 0) { "WebP animé : importez un GIF pour préserver l’animation." }
    }
    if (mime == "image/png") {
        var offset = 8
        while (offset + 12 <= data.size) {
            var n = 0L
            for (i in 0..3) n = (n shl 8) or (data[offset+i].toInt() and 255).toLong()
            require(n <= data.size-offset-12)
            val chunk = data.copyOfRange(offset+4,offset+8).decodeToString()
            require(chunk != "acTL") { "PNG animé : importez un GIF pour préserver l’animation." }
            if (chunk == "IDAT" || chunk == "IEND") break
            offset += n.toInt()+12
        }
    }
}
