package com.kovelyx.tv.core.player

import java.io.IOException
import okhttp3.ResponseBody

private const val MAX_SUBTITLE_BYTES = 4L * 1024 * 1024

internal fun ResponseBody.readSubtitleBytes(): ByteArray {
    if (contentLength() > MAX_SUBTITLE_BYTES) throw IOException("Subtitle exceeds size limit")
    val source = source()
    if (source.request(MAX_SUBTITLE_BYTES + 1)) throw IOException("Subtitle exceeds size limit")
    return source.readByteArray()
}
