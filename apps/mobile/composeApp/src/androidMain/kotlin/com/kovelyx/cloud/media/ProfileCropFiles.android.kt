package com.kovelyx.cloud.media

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import java.io.File
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal actual fun rememberProfileCropFiles(): ProfileCropFiles? {
    val context = LocalContext.current.applicationContext
    return remember(context) { AndroidProfileCropFiles(context) }
}

private class AndroidProfileCropFiles(private val context: Context) : ProfileCropFiles {
    private val dir get() = File(context.filesDir, "kovelyx-profile-media").canonicalFile
    private fun source(uri: String): File {
        require(uri.startsWith("file:"))
        val file = File(requireNotNull(Uri.parse(uri).path)).canonicalFile
        val cloud = File(context.filesDir,"kovelyx-cloud-profile-media").canonicalFile
        require(file.parentFile == dir || file.parentFile == cloud) { "Choisissez une image privée importée dans Kovelyx." }
        require(file.isFile && file.length() in 12..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Image indisponible ou supérieure à 18 Mo." }
        return file
    }
    override fun isManaged(uri: String) = runCatching { source(uri); true }.getOrDefault(false)
    private fun orientation(file: File, data: ByteArray): Int =
        if (profileOriginalMime(data.copyOfRange(0,12)) == "image/jpeg")
            runCatching { ExifInterface(file.path).getAttributeInt(ExifInterface.TAG_ORIENTATION,1) }.getOrDefault(1)
        else 1
    private fun size(file: File, data: ByteArray): CropSize {
        if (profileOriginalMime(data.copyOfRange(0,12)) == "image/gif") return ProfileGifCrop.size(data)
        checkStaticCropFormat(data)
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path,options)
        val raw = CropSize(options.outWidth,options.outHeight)
        return if (orientation(file,data) in 5..8) CropSize(raw.height,raw.width) else raw
    }
    override suspend fun dimensions(uri: String) = withContext(Dispatchers.IO) {
        val file = source(uri)
        size(file,file.readBytes())
    }
    override suspend fun crop(uri: String, rect: CropRect): String = withContext(Dispatchers.IO) {
        val file = source(uri); val data = file.readBytes()
        checkCropBounds(size(file,data),rect)
        check(dir.isDirectory || dir.mkdirs())
        val gif = profileOriginalMime(data.copyOfRange(0,12)) == "image/gif"
        val target = File(dir,"crop-"+UUID.randomUUID()+if(gif) ".gif" else ".png")
        val pending = File.createTempFile("crop-",".tmp",dir)
        try {
            if (gif) pending.writeBytes(ProfileGifCrop.crop(data,rect)) else {
                val bitmap = requireNotNull(BitmapFactory.decodeFile(file.path)) { "Impossible de décoder l’image." }
                var oriented = bitmap
                var cropped: Bitmap? = null
                try {
                    val matrix = Matrix()
                    when(orientation(file,data)) {
                        2 -> matrix.setScale(-1f,1f)
                        3 -> matrix.setRotate(180f)
                        4 -> matrix.setScale(1f,-1f)
                        5 -> { matrix.setRotate(90f); matrix.postScale(-1f,1f) }
                        6 -> matrix.setRotate(90f)
                        7 -> { matrix.setRotate(-90f); matrix.postScale(-1f,1f) }
                        8 -> matrix.setRotate(-90f)
                    }
                    if(!matrix.isIdentity) oriented = Bitmap.createBitmap(bitmap,0,0,bitmap.width,bitmap.height,matrix,true)
                    val cut = Bitmap.createBitmap(oriented,rect.left,rect.top,rect.width,rect.height)
                    cropped = cut
                    pending.outputStream().use { check(cut.compress(Bitmap.CompressFormat.PNG,100,it)) }
                } finally {
                    cropped?.takeIf { it !== oriented && it !== bitmap }?.recycle()
                    if(oriented !== bitmap) oriented.recycle()
                    bitmap.recycle()
                }
            }
            require(pending.length() in 1..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Recadrage supérieur à 18 Mo. Réduisez la zone sélectionnée." }
            check(pending.renameTo(target))
            Uri.fromFile(target).toString()
        } finally { pending.delete() }
    }
}
