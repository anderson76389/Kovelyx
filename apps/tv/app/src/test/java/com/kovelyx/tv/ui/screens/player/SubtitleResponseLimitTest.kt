package com.kovelyx.tv.ui.screens.player

import com.kovelyx.tv.core.player.readSubtitleBytes
import java.io.IOException
import okhttp3.MediaType
import okhttp3.ResponseBody
import okio.Buffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SubtitleResponseLimitTest {
    private fun body(bytes: ByteArray, length: Long) = object : ResponseBody() {
        private val buffer = Buffer().write(bytes)
        override fun contentType(): MediaType? = null
        override fun contentLength(): Long = length
        override fun source() = buffer
    }

    @Test
    fun acceptsExactLimitAndRejectsOversizedUnknownOrIncorrectLength() {
        val limit = 4 * 1024 * 1024
        val exact = ByteArray(limit)
        assertArrayEquals(exact, body(exact, -1).readSubtitleBytes())
        for (length in listOf(-1L, 10L, limit + 1L)) {
            val result = runCatching { body(ByteArray(limit + 1), length).readSubtitleBytes() }
            assertTrue(result.exceptionOrNull() is IOException)
        }
    }
}
