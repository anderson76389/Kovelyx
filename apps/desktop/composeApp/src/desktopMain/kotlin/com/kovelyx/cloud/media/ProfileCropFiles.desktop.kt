package com.kovelyx.cloud.media

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import com.kovelyx.app.core.storage.DesktopStorage
import com.kovelyx.app.features.profiles.ProfileLocalImages
import java.io.ByteArrayInputStream
import java.io.File
import java.net.URI
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.UUID
import javax.imageio.ImageIO
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal actual fun rememberProfileCropFiles(): ProfileCropFiles? =
    remember { if (ProfileLocalImages.supported) DesktopProfileCropFiles() else null }

private class DesktopProfileCropFiles : ProfileCropFiles {
    private val dir get() = DesktopStorage.rootDir.resolve("profile-media")
    override fun isManaged(uri: String) = ProfileLocalImages.isManagedUri(uri)
    private fun source(uri: String): ByteArray {
        require(isManaged(uri)) { "Choisissez une image privée importée dans Kovelyx." }
        val file=File(URI(uri))
        require(file.length() in 12..MAX_PROFILE_MEDIA_BYTES.toLong())
        return file.readBytes()
    }
    private fun staticImage(data: ByteArray): java.awt.image.BufferedImage {
        checkStaticCropFormat(data)
        // Skia handles WebP; ImageIO handles standard JPEG/PNG.
        return org.jetbrains.skia.Image.makeFromEncoded(data).use { image ->
            CropSize(image.width,image.height)
            val png = requireNotNull(image.encodeToData(org.jetbrains.skia.EncodedImageFormat.PNG)).use { it.bytes }
            requireNotNull(ImageIO.read(ByteArrayInputStream(png))) { "Impossible de décoder l’image." }
        }
    }
    override suspend fun dimensions(uri: String): CropSize = withContext(Dispatchers.IO) {
        val data=source(uri)
        if(profileOriginalMime(data.copyOfRange(0,12))=="image/gif") ProfileGifCrop.size(data)
        else { val image=staticImage(data); try { CropSize(image.width,image.height) } finally { image.flush() } }
    }
    override suspend fun crop(uri: String, rect: CropRect): String = withContext(Dispatchers.IO) {
        val data=source(uri)
        val gif=profileOriginalMime(data.copyOfRange(0,12))=="image/gif"
        Files.createDirectories(dir)
        val pending=Files.createTempFile(dir,"crop-",".tmp")
        val target=dir.resolve("crop-"+UUID.randomUUID()+if(gif) ".gif" else ".png")
        try {
            if(gif) Files.write(pending,ProfileGifCrop.crop(data,rect)) else {
                val image=staticImage(data)
                try {
                    checkCropBounds(CropSize(image.width,image.height),rect)
                    check(ImageIO.write(image.getSubimage(rect.left,rect.top,rect.width,rect.height),"png",pending.toFile()))
                } finally { image.flush() }
            }
            require(Files.size(pending) in 1..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Recadrage supérieur à 18 Mo. Réduisez la zone sélectionnée." }
            Files.move(pending,target,StandardCopyOption.REPLACE_EXISTING)
            target.toUri().toString()
        } finally { Files.deleteIfExists(pending) }
    }
}
