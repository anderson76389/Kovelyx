package com.kovelyx.cloud.media

/** Lossless palette-index crop of GIF images. Keeps frame delays, looping and
 * disposal; frames outside the crop become transparent timed no-ops. */
internal object GifProfileCrop {
    private const val LIMIT = 18_000_000
    fun size(bytes: ByteArray): ProfileCropSize {
        require(bytes.size in 13..LIMIT && isProfileGif(bytes))
        return ProfileCropSize(u16(bytes, 6), u16(bytes, 8))
    }
    fun crop(bytes: ByteArray, spec: ProfileCropSpec): ByteArray {
        val screen = size(bytes)
        val rect = spec.rect(screen)
        if (rect.left == 0 && rect.top == 0 && rect.width == screen.width && rect.height == screen.height) return bytes
        val r = Reader(bytes)
        val w = Writer()
        val header = r.take(13)
        w.put(header.copyOfRange(0, 6)); w.short(rect.width); w.short(rect.height); w.put(header.copyOfRange(10, 13))
        val global = u(header[10])
        if (global and 128 != 0) w.put(r.take(3 * (2 shl (global and 7))))
        var gce: ByteArray? = null
        var frames = 0
        var work = 0L
        while (true) {
            when (val marker = r.byte()) {
                0x3b -> { require(frames > 0 && gce == null); w.byte(marker); return w.result() }
                0x21 -> {
                    val start = r.pos - 1
                    val label = r.byte()
                    require(label != 0x01) { "GIF avec bloc de texte non pris en charge." }
                    r.blocks()
                    val ext = bytes.copyOfRange(start, r.pos)
                    if (label == 0xf9) { require(ext.size == 8 && u(ext[2]) == 4 && gce == null); gce = ext }
                    else w.put(ext)
                }
                0x2c -> {
                    require(++frames <= 2000) { "GIF trop long pour le recadrage." }
                    val descriptor = r.take(9)
                    val left = u16(descriptor, 0); val top = u16(descriptor, 2)
                    val width = u16(descriptor, 4); val height = u16(descriptor, 6)
                    val packed = u(descriptor[8])
                    require(width > 0 && height > 0 && left + width <= screen.width && top + height <= screen.height)
                    val palette = if (packed and 128 != 0) r.take(3 * (2 shl (packed and 7))) else byteArrayOf()
                    require(palette.isNotEmpty() || global and 128 != 0)
                    val min = r.byte(); require(min in 2..8)
                    val start = r.pos
                    val encoded = r.blocks()
                    val x0 = maxOf(left, rect.left); val y0 = maxOf(top, rect.top)
                    val x1 = minOf(left + width, rect.right); val y1 = minOf(top + height, rect.bottom)
                    if (x1 <= x0 || y1 <= y0) {
                        val delayLo = gce?.get(4)?.let(::u) ?: 0; val delayHi = gce?.get(5)?.let(::u) ?: 0
                        val flags = (gce?.get(3)?.let(::u) ?: 0) and 2
                        w.put(byteArrayOf(0x21, 0xf9.toByte(), 4, (5 or flags).toByte(), delayLo.toByte(), delayHi.toByte(), 0, 0))
                        w.byte(0x2c); w.short(0); w.short(0); w.short(1); w.short(1); w.byte(128)
                        w.put(ByteArray(6)); w.byte(2); w.blocks(encode(byteArrayOf(0), 2))
                    } else {
                        val cw = x1 - x0; val ch = y1 - y0
                        val unchanged = cw == width && ch == height
                        gce?.let(w::put)
                        w.byte(0x2c); w.short(x0 - rect.left); w.short(y0 - rect.top); w.short(cw); w.short(ch)
                        w.byte(if (unchanged) packed else packed and 0xbf); w.put(palette); w.byte(min)
                        if (unchanged) w.put(bytes.copyOfRange(start, r.pos)) else {
                            work += width.toLong() * height
                            require(work <= 160_000_000L) { "GIF trop volumineux à recadrer." }
                            val pixels = decode(encoded, min, width * height)
                            val result = ByteArray(cw * ch)
                            fun copyRow(row: Int, encodedRow: Int) {
                                if (row in (y0 - top) until (y1 - top)) {
                                    val offset = encodedRow * width + x0 - left
                                    pixels.copyInto(result, (row - y0 + top) * cw, offset, offset + cw)
                                }
                            }
                            if (packed and 64 != 0) {
                                var i = 0
                                for ((first, step) in listOf(0 to 8, 4 to 8, 2 to 4, 1 to 2)) for (row in first until height step step) copyRow(row, i++)
                            } else for (row in 0 until height) copyRow(row, row)
                            w.blocks(encode(result, min))
                        }
                    }
                    gce = null
                }
                else -> error("Bloc GIF invalide.")
            }
        }
    }
    private fun u(value: Byte) = value.toInt() and 255
    private fun u16(bytes: ByteArray, i: Int) = u(bytes[i]) or (u(bytes[i + 1]) shl 8)
    private class Reader(private val data: ByteArray) {
        var pos = 0; private set
        fun byte(): Int { require(pos < data.size) { "GIF tronqué." }; return u(data[pos++]) }
        fun take(n: Int): ByteArray { require(n >= 0 && n <= data.size - pos) { "GIF tronqué." }; return data.copyOfRange(pos, pos + n).also { pos += n } }
        fun blocks(): ByteArray { val w = Writer(); while (true) { val n = byte(); if (n == 0) return w.result(); w.put(take(n)) } }
    }
    private class Writer {
        private var data = ByteArray(256); private var length = 0
        private fun reserve(n: Int) { require(n <= LIMIT - length) { "Le GIF recadré dépasse 18 Mo." }; if (length + n > data.size) data = data.copyOf(minOf(LIMIT, maxOf(length + n, data.size * 2))) }
        fun byte(n: Int) { reserve(1); data[length++] = n.toByte() }
        fun short(n: Int) { byte(n); byte(n ushr 8) }
        fun put(bytes: ByteArray) { reserve(bytes.size); bytes.copyInto(data, length); length += bytes.size }
        fun blocks(bytes: ByteArray) { var start = 0; while (start < bytes.size) { val n = minOf(255, bytes.size - start); byte(n); put(bytes.copyOfRange(start, start + n)); start += n }; byte(0) }
        fun result() = data.copyOf(length)
    }
    internal fun decode(data: ByteArray, min: Int, count: Int): ByteArray {
        val clear = 1 shl min; val end = clear + 1
        var next = end + 1; var bits = min + 1; var previous = -1; var bit = 0; var pos = 0
        val prefix = IntArray(4096); val suffix = ByteArray(4096); val stack = ByteArray(4097); val out = ByteArray(count)
        fun read(): Int { require(bit + bits <= data.size * 8) { "Flux LZW tronqué." }; var v = 0; repeat(bits) { i -> v = v or (((u(data[(bit + i) / 8]) ushr ((bit + i) % 8)) and 1) shl i) }; bit += bits; return v }
        fun emit(v: Int) { require(pos < count); out[pos++] = v.toByte() }
        while (true) {
            val code = read()
            if (code == clear) { next = end + 1; bits = min + 1; previous = -1; continue }
            if (code == end) { require(pos == count); return out }
            require(code < next || (code == next && previous >= 0 && next < 4096))
            var current = if (code == next) previous else code
            var length = 0
            while (current >= clear) { require(current in (end + 1) until next && length < 4096); stack[length++] = suffix[current]; current = prefix[current] }
            val first = current
            emit(first)
            for (i in length - 1 downTo 0) emit(u(stack[i]))
            if (code == next) emit(first)
            if (previous >= 0 && next < 4096) { prefix[next] = previous; suffix[next] = first.toByte(); next++; if (next == (1 shl bits) && bits < 12) bits++ }
            previous = code
        }
    }
    internal fun encode(data: ByteArray, min: Int): ByteArray {
        require(data.isNotEmpty()); val clear = 1 shl min; val end = clear + 1
        var next = end + 1; var bits = min + 1; var buffer = 0; var used = 0
        val w = Writer(); val dictionary = HashMap<Int, Int>()
        fun emit(code: Int) { buffer = buffer or (code shl used); used += bits; while (used >= 8) { w.byte(buffer and 255); buffer = buffer ushr 8; used -= 8 } }
        emit(clear); var previous = u(data[0]); require(previous < clear)
        for (i in 1 until data.size) {
            val value = u(data[i]); require(value < clear)
            val key = (previous shl 8) or value; val existing = dictionary[key]
            if (existing != null) previous = existing else {
                emit(previous)
                if (next < 4096) { dictionary[key] = next++; if (next > (1 shl bits) && bits < 12) bits++ }
                else { emit(clear); dictionary.clear(); next = end + 1; bits = min + 1 }
                previous = value
            }
        }
        emit(previous); if (next == (1 shl bits) && bits < 12) bits++; emit(end); if (used > 0) w.byte(buffer)
        return w.result()
    }
}
