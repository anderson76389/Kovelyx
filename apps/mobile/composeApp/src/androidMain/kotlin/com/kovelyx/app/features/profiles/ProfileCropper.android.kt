package com.kovelyx.app.features.profiles

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.net.Uri
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import com.kovelyx.cloud.media.*
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

@Composable internal actual fun rememberProfileCropper(): ProfileCropper {
    val context = LocalContext.current.applicationContext
    return remember(context) { AndroidProfileCropper(context) }
}

private class AndroidProfileCropper(private val context: Context) : ProfileCropper {
    private fun file(uri: String): File {
        val parsed = Uri.parse(uri)
        require(parsed.scheme == "file" && parsed.authority.isNullOrEmpty())
        val file = File(requireNotNull(parsed.path)).canonicalFile
        val root = context.filesDir.canonicalFile
        require(listOf("kovelyx-profile-media", "kovelyx-cloud-profile-media").any {
            file.path.startsWith(File(root, it).path + File.separator)
        } && file.isFile) { "Choisissez une image personnelle enregistrée dans Kovelyx." }
        return file
    }
    override fun accepts(uri: String) = runCatching { file(uri); true }.getOrDefault(false)
    private fun bytes(uri: String): ByteArray {
        val file = file(uri)
        require(file.length() in 1..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Image supérieure à 18 Mo." }
        return file.readBytes()
    }
    private fun decode(bytes: ByteArray, mime: String): Bitmap {
        requireStaticProfileCrop(bytes, mime)
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        ProfileCropSize(bounds.outWidth, bounds.outHeight)
        return requireNotNull(BitmapFactory.decodeByteArray(bytes, 0, bytes.size,
            BitmapFactory.Options().apply { inPreferredConfig = Bitmap.Config.ARGB_8888 })) { "Image illisible." }
    }
    private fun orientation(bytes: ByteArray, mime: String) =
        if (mime == "image/jpeg") jpegProfileOrientation(bytes) else 1
    private fun render(source: Bitmap, orientation: Int, rect: ProfileCropRect, outWidth: Int, outHeight: Int): Bitmap {
        val output = Bitmap.createBitmap(outWidth, outHeight, Bitmap.Config.ARGB_8888)
        val m = profileCropTransform(orientation, source.width, source.height)
        val matrix = Matrix().apply {
            setValues(floatArrayOf(m[0], m[1], m[2], m[3], m[4], m[5], 0f, 0f, 1f))
            postTranslate(-rect.left.toFloat(), -rect.top.toFloat())
            postScale(outWidth.toFloat() / rect.width, outHeight.toFloat() / rect.height)
        }
        Canvas(output).drawBitmap(source, matrix, Paint(Paint.FILTER_BITMAP_FLAG))
        return output
    }
    override suspend fun inspect(uri: String): ProfileCropPreview = withContext(Dispatchers.IO) {
        val bytes = bytes(uri)
        val mime = requireNotNull(profileOriginalMime(bytes))
        if (mime == "image/gif") return@withContext ProfileCropPreview(GifProfileCrop.size(bytes), uri)
        val source = decode(bytes, mime)
        try {
            val orientation = orientation(bytes, mime)
            val size = uprightProfileSize(source.width, source.height, orientation)
            val scale = minOf(1.0, 512.0 / maxOf(size.width, size.height))
            val image = render(source, orientation, ProfileCropRect(0, 0, size.width, size.height),
                (size.width * scale).roundToInt().coerceAtLeast(1), (size.height * scale).roundToInt().coerceAtLeast(1))
            try {
                val output = ByteArrayOutputStream()
                check(image.compress(Bitmap.CompressFormat.PNG, 100, output))
                ProfileCropPreview(size, output.toByteArray())
            } finally { image.recycle() }
        } finally { source.recycle() }
    }
    override suspend fun crop(uri: String, spec: ProfileCropSpec): String = withContext(Dispatchers.IO) {
        val bytes = bytes(uri)
        val mime = requireNotNull(profileOriginalMime(bytes))
        val folder = File(context.filesDir, "kovelyx-profile-media")
        check(folder.isDirectory || folder.mkdirs())
        val temp = File.createTempFile("crop-", ".tmp", folder)
        try {
            val extension = if (mime == "image/gif") {
                val cropped = GifProfileCrop.crop(bytes, spec)
                if (cropped === bytes) return@withContext uri
                temp.writeBytes(cropped)
                ".gif"
            } else {
                val source = decode(bytes, mime)
                try {
                    val orientation = orientation(bytes, mime)
                    val size = uprightProfileSize(source.width, source.height, orientation)
                    val rect = spec.rect(size)
                    if (rect.left == 0 && rect.top == 0 && rect.width == size.width && rect.height == size.height) return@withContext uri
                    val output = render(source, orientation, rect, rect.width, rect.height)
                    try { temp.outputStream().use { check(output.compress(Bitmap.CompressFormat.PNG, 100, it)) } }
                    finally { output.recycle() }
                } finally { source.recycle() }
                ".png"
            }
            require(temp.length() in 1..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Le recadrage dépasse 18 Mo ; original conservé." }
            val target = File(folder, "crop-" + UUID.randomUUID().toString() + extension)
            check(temp.renameTo(target)) { "Impossible de conserver le recadrage." }
            Uri.fromFile(target).toString()
        } finally { temp.delete() }
    }
}
