package com.kovelyx.cloud.media

/** Reject other animated formats rather than replacing them with their first frame. */
internal fun requireStaticProfileCrop(bytes: ByteArray, mime: String) {
    require(mime in setOf("image/jpeg", "image/png", "image/webp"))
    fun at(i: Int, s: String) = i >= 0 && i + s.length <= bytes.size &&
        s.indices.all { (bytes[i + it].toInt() and 255) == s[it].code }
    if (mime == "image/webp") {
        require(!(at(12, "VP8X") && bytes.size > 20 && (bytes[20].toInt() and 2) != 0)) {
            "WebP animé : utilisez un GIF pour préserver l’animation."
        }
    }
    if (mime == "image/png") {
        var i = 8
        while (i + 12 <= bytes.size) {
            var n = 0L
            for (j in 0..3) n = (n shl 8) or (bytes[i + j].toLong() and 255)
            require(n <= bytes.size - i - 12) { "PNG incomplet." }
            require(!at(i + 4, "acTL")) { "PNG animé : utilisez un GIF pour préserver l’animation." }
            if (at(i + 4, "IEND")) return
            i += n.toInt() + 12
        }
        error("PNG incomplet.")
    }
}

/** JPEG camera orientation, read from a bounded EXIF IFD0; never follows other offsets. */
internal fun jpegProfileOrientation(bytes: ByteArray): Int {
    fun u(i: Int) = bytes[i].toInt() and 255
    fun be16(i: Int) = (u(i) shl 8) or u(i + 1)
    if (bytes.size < 4 || u(0) != 255 || u(1) != 216) return 1
    var i = 2
    while (i + 4 <= bytes.size && u(i) == 255) {
        while (i < bytes.size && u(i) == 255) i++
        if (i >= bytes.size) return 1
        val marker = u(i++)
        if (marker == 218 || marker == 217 || i + 2 > bytes.size) return 1
        val length = be16(i)
        if (length < 2 || length > bytes.size - i) return 1
        val end = i + length
        val t = i + 8
        if (marker == 225 && t + 8 <= end &&
            bytes.copyOfRange(i + 2, t).contentEquals(byteArrayOf(69, 120, 105, 102, 0, 0))) {
            val little = u(t) == 73 && u(t + 1) == 73
            if (!little && (u(t) != 77 || u(t + 1) != 77)) return 1
            fun n16(p: Int) = if (little) u(p) or (u(p + 1) shl 8) else be16(p)
            fun n32(p: Int): Long {
                var value = 0L
                for (j in if (little) 3 downTo 0 else 0..3) value = (value shl 8) or u(p + j).toLong()
                return value
            }
            if (n16(t + 2) != 42) return 1
            val offset = n32(t + 4)
            if (offset > end - t - 2) return 1
            val ifd = t + offset.toInt()
            val count = n16(ifd)
            for (j in 0 until count) {
                val p = ifd + 2 + 12 * j
                if (p + 12 > end) break
                if (n16(p) == 0x112 && n16(p + 2) == 3 && n32(p + 4) == 1L)
                    return n16(p + 8).takeIf { it in 1..8 } ?: 1
            }
        }
        i = end
    }
    return 1
}

/** Raw pixel edge coordinates -> upright pixel edge coordinates. */
internal fun profileCropTransform(orientation: Int, width: Int, height: Int): FloatArray {
    val w = width.toFloat(); val h = height.toFloat()
    return when (orientation) {
        2 -> floatArrayOf(-1f, 0f, w, 0f, 1f, 0f)
        3 -> floatArrayOf(-1f, 0f, w, 0f, -1f, h)
        4 -> floatArrayOf(1f, 0f, 0f, 0f, -1f, h)
        5 -> floatArrayOf(0f, 1f, 0f, 1f, 0f, 0f)
        6 -> floatArrayOf(0f, -1f, h, 1f, 0f, 0f)
        7 -> floatArrayOf(0f, -1f, h, -1f, 0f, w)
        8 -> floatArrayOf(0f, 1f, 0f, -1f, 0f, w)
        else -> floatArrayOf(1f, 0f, 0f, 0f, 1f, 0f)
    }
}
internal fun uprightProfileSize(width: Int, height: Int, orientation: Int) =
    if (orientation in 5..8) ProfileCropSize(height, width) else ProfileCropSize(width, height)

/** Map an upright crop back to the raw encoded image without decoding the rest. */
internal fun rawProfileCropRect(rect: ProfileCropRect, raw: ProfileCropSize, orientation: Int): ProfileCropRect =
    when (orientation) {
        2 -> ProfileCropRect(raw.width - rect.right, rect.top, rect.width, rect.height)
        3 -> ProfileCropRect(raw.width - rect.right, raw.height - rect.bottom, rect.width, rect.height)
        4 -> ProfileCropRect(rect.left, raw.height - rect.bottom, rect.width, rect.height)
        5 -> ProfileCropRect(rect.top, rect.left, rect.height, rect.width)
        6 -> ProfileCropRect(rect.top, raw.height - rect.right, rect.height, rect.width)
        7 -> ProfileCropRect(raw.width - rect.bottom, raw.height - rect.right, rect.height, rect.width)
        8 -> ProfileCropRect(raw.width - rect.bottom, rect.left, rect.height, rect.width)
        else -> rect
    }
