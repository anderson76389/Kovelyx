package com.kovelyx.maintenance.ui

import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import coil3.imageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.request.allowHardware
import coil3.toBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal suspend fun androidProfileThumbnail(context: Context, source: String): ImageBitmap? =
    withContext(Dispatchers.IO) {
        // Decode a still frame for local GIFs without starting another animation.
        if (source.startsWith("file:")) {
            val file = java.io.File(Uri.parse(source).path ?: return@withContext null).canonicalFile
            val path = file.path
            if (listOf(context.filesDir, context.cacheDir).none {
                    path.startsWith(it.canonicalPath + java.io.File.separator)
                }) return@withContext null
            val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(path, options)
            if (options.outWidth <= 0 || options.outHeight <= 0 ||
                options.outWidth.toLong() * options.outHeight > 32_000_000L) return@withContext null
            options.inJustDecodeBounds = false
            options.inSampleSize = 1
            while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize > 96) {
                options.inSampleSize *= 2
            }
            return@withContext BitmapFactory.decodeFile(path, options)?.asImageBitmap()
        }
        val request = ImageRequest.Builder(context).data(source).size(64, 64)
            .allowHardware(false).build()
        val result = context.imageLoader.execute(request) as? SuccessResult ?: return@withContext null
        result.image.toBitmap(64, 64).asImageBitmap()
    }
