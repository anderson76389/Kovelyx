package com.kovelyx.maintenance

import com.kovelyx.cloud.catalogues.TitleStorage
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** 128 replaceable slots of at most 64 KiB. No user-controlled path segments. */
internal class TitlePageFiles(private val cache: () -> File) : TitleStorage {
    override fun nowMs(): Long = System.currentTimeMillis()

    private fun file(slot: Int): File {
        require(slot in 0..127)
        return File(File(cache(), "public-titles-v1"), "$slot.json")
    }

    override suspend fun read(slot: Int): String? = withContext(Dispatchers.IO) {
        val target = file(slot)
        val length = target.length()
        if (length !in 1L..65536L || !target.isFile) return@withContext null
        target.inputStream().use { input ->
            val bytes = ByteArray(length.toInt() + 1)
            var count = 0
            while (count < bytes.size) {
                val n = input.read(bytes, count, bytes.size - count)
                if (n < 0) break
                count += n
            }
            if (count == bytes.size - 1) bytes.decodeToString(0, count, throwOnInvalidSequence = true) else null
        }
    }

    override suspend fun replace(slot: Int, json: String) = withContext(Dispatchers.IO) {
        val bytes = json.encodeToByteArray()
        if (bytes.size > 65536) return@withContext
        val target = file(slot)
        val parent = checkNotNull(target.parentFile)
        if (!parent.isDirectory && !parent.mkdirs() && !parent.isDirectory) return@withContext
        val temp = File.createTempFile("page-", ".tmp", parent)
        try {
            temp.writeBytes(bytes)
            // A failed rename leaves the last complete page untouched.
            if (!temp.renameTo(target)) return@withContext
        } finally {
            temp.delete()
        }
        Unit
    }
}
