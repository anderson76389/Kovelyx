package com.kovelyx.app.features.profiles

import androidx.compose.runtime.Composable
import com.kovelyx.app.core.storage.DesktopStorage
import com.kovelyx.cloud.media.*
import java.awt.RenderingHints
import java.awt.geom.AffineTransform
import java.awt.image.BufferedImage
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.net.URI
import java.nio.file.Files
import java.nio.file.Path
import java.util.UUID
import javax.imageio.ImageIO
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

@Composable internal actual fun rememberProfileCropper(): ProfileCropper? =
    DesktopProfileCropper.takeIf { ProfileLocalImages.supported }

private object DesktopProfileCropper : ProfileCropper {
    override fun accepts(uri: String) = ProfileLocalImages.isManagedUri(uri)
    private fun bytes(uri: String): ByteArray {
        require(accepts(uri)) { "Choisissez une image personnelle enregistrée dans Kovelyx." }
        val file = Path.of(URI(uri)).toRealPath()
        val root = DesktopStorage.rootDir.toRealPath()
        require(file.startsWith(root.resolve("profile-media")) || file.startsWith(root.resolve("cloud-profile-media")))
        require(Files.size(file) in 1..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Image supérieure à 18 Mo." }
        return Files.readAllBytes(file)
    }
    private fun decode(bytes: ByteArray, mime: String): BufferedImage {
        requireStaticProfileCrop(bytes, mime)
        val decoded = ImageIO.createImageInputStream(ByteArrayInputStream(bytes)).use { stream ->
            val readers = ImageIO.getImageReaders(stream)
            if (!readers.hasNext()) null else {
                val reader = readers.next()
                try {
                    reader.input = stream
                    ProfileCropSize(reader.getWidth(0), reader.getHeight(0))
                    reader.read(0)
                } finally { reader.dispose() }
            }
        }
        if (decoded != null) return decoded
        require(mime == "image/webp") { "Format illisible." }
        val png = org.jetbrains.skia.Image.makeFromEncoded(bytes).use { image ->
            ProfileCropSize(image.width, image.height)
            requireNotNull(image.encodeToData(org.jetbrains.skia.EncodedImageFormat.PNG)).use { it.bytes }
        }
        return requireNotNull(ImageIO.read(ByteArrayInputStream(png))) { "Image WebP illisible." }
    }
    private fun orientation(bytes: ByteArray, mime: String) =
        if (mime == "image/jpeg") jpegProfileOrientation(bytes) else 1

    private fun render(source: BufferedImage, orientation: Int, rect: ProfileCropRect, outWidth: Int, outHeight: Int): BufferedImage {
        val output = BufferedImage(outWidth, outHeight, BufferedImage.TYPE_INT_ARGB)
        val g = output.createGraphics()
        try {
            g.setRenderingHint(RenderingHints.KEY_INTERPOLATION, RenderingHints.VALUE_INTERPOLATION_BICUBIC)
            g.scale(outWidth.toDouble() / rect.width, outHeight.toDouble() / rect.height)
            g.translate(-rect.left.toDouble(), -rect.top.toDouble())
            val m = profileCropTransform(orientation, source.width, source.height)
            g.drawImage(source, AffineTransform(m[0].toDouble(), m[3].toDouble(), m[1].toDouble(), m[4].toDouble(),
                m[2].toDouble(), m[5].toDouble()), null)
        } finally { g.dispose() }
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
                check(ImageIO.write(image, "png", output))
                ProfileCropPreview(size, output.toByteArray())
            } finally { image.flush() }
        } finally { source.flush() }
    }
    override suspend fun crop(uri: String, spec: ProfileCropSpec): String = withContext(Dispatchers.IO) {
        val bytes = bytes(uri)
        val mime = requireNotNull(profileOriginalMime(bytes))
        val folder = DesktopStorage.rootDir.resolve("profile-media")
        Files.createDirectories(folder)
        val temp = Files.createTempFile(folder, "crop-", ".tmp")
        try {
            val extension = if (mime == "image/gif") {
                val cropped = GifProfileCrop.crop(bytes, spec)
                if (cropped === bytes) return@withContext uri
                Files.write(temp, cropped)
                ".gif"
            } else {
                val source = decode(bytes, mime)
                try {
                    val orientation = orientation(bytes, mime)
                    val size = uprightProfileSize(source.width, source.height, orientation)
                    val rect = spec.rect(size)
                    if (rect.left == 0 && rect.top == 0 && rect.width == size.width && rect.height == size.height) return@withContext uri
                    val output = render(source, orientation, rect, rect.width, rect.height)
                    try { check(ImageIO.write(output, "png", temp.toFile())) }
                    finally { output.flush() }
                } finally { source.flush() }
                ".png"
            }
            require(Files.size(temp) in 1..MAX_PROFILE_MEDIA_BYTES.toLong()) { "Le recadrage dépasse 18 Mo ; original conservé." }
            val target = folder.resolve("crop-" + UUID.randomUUID().toString() + extension)
            Files.move(temp, target)
            target.toUri().toString()
        } finally { Files.deleteIfExists(temp) }
    }
}
