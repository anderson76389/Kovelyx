package com.kovelyx.app.features.profiles

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import com.kovelyx.app.core.ui.KovelyxAsyncImage as AsyncImage
import com.kovelyx.cloud.media.ProfileCropSize
import com.kovelyx.cloud.media.ProfileCropSpec
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

internal data class ProfileCropPreview(val size: ProfileCropSize, val model: Any)
internal interface ProfileCropper {
    fun accepts(uri: String): Boolean
    suspend fun inspect(uri: String): ProfileCropPreview
    suspend fun crop(uri: String, spec: ProfileCropSpec): String
}
@Composable internal expect fun rememberProfileCropper(): ProfileCropper?

@Composable
internal fun ProfileCropDialog(
    uri: String,
    background: Boolean,
    cropper: ProfileCropper,
    onCancel: () -> Unit,
    onApply: (String) -> Unit,
) {
    var preview by remember(uri) { mutableStateOf<ProfileCropPreview?>(null) }
    var error by remember(uri) { mutableStateOf<String?>(null) }
    var busy by remember(uri) { mutableStateOf(false) }
    var ratio by remember(uri, background) { mutableStateOf(if (background) 16f / 9f else 1f) }
    var zoom by remember(uri) { mutableStateOf(1f) }
    var x by remember(uri) { mutableStateOf(0f) }
    var y by remember(uri) { mutableStateOf(0f) }
    val scope = rememberCoroutineScope()
    val spec = ProfileCropSpec(ratio, zoom, x, y)
    LaunchedEffect(uri, cropper) {
        try { preview = cropper.inspect(uri) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (failure: Exception) { error = failure.message?.takeIf { it.isNotBlank() } ?: "Impossible de lire cette image." }
    }
    AlertDialog(
        onDismissRequest = { if (!busy) onCancel() },
        title = { Text(if (background) "Recadrer le fond" else "Recadrer la photo ou le GIF") },
        text = {
            Column(
                modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val source = preview
                if (source == null && error == null) {
                    CircularProgressIndicator(modifier = Modifier.align(Alignment.CenterHorizontally))
                }
                if (source != null) {
                    if (background) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(selected = ratio > 1f, onClick = { ratio = 16f / 9f; zoom = 1f; x = 0f; y = 0f },
                            label = { Text("Paysage") }, enabled = !busy)
                        FilterChip(selected = ratio < 1f, onClick = { ratio = 9f / 16f; zoom = 1f; x = 0f; y = 0f },
                            label = { Text("Portrait") }, enabled = !busy)
                    }
                    val rect = spec.rect(source.size)
                    val moveX = source.size.width - rect.width
                    val moveY = source.size.height - rect.height
                    BoxWithConstraints(Modifier.fillMaxWidth().height(170.dp).background(Color.Black)) {
                        val fit = minOf(maxWidth.value / source.size.width, maxHeight.value / source.size.height)
                        Box(Modifier.align(Alignment.Center).size((source.size.width * fit).dp, (source.size.height * fit).dp)) {
                            AsyncImage(model = source.model, contentDescription = "Aperçu de l’image à recadrer",
                                modifier = Modifier.fillMaxSize(), contentScale = ContentScale.FillBounds)
                            Canvas(Modifier.fillMaxSize().pointerInput(source.size, ratio, zoom, busy) {
                                if (!busy) detectDragGestures { change, amount ->
                                    change.consume()
                                    if (moveX > 0) x = (x + 2f * amount.x * source.size.width / size.width / moveX).coerceIn(-1f, 1f)
                                    if (moveY > 0) y = (y + 2f * amount.y * source.size.height / size.height / moveY).coerceIn(-1f, 1f)
                                }
                            }) {
                                val sx = size.width / source.size.width; val sy = size.height / source.size.height
                                val left = rect.left * sx; val top = rect.top * sy
                                val right = rect.right * sx; val bottom = rect.bottom * sy
                                val shade = Color.Black.copy(alpha = 0.62f)
                                drawRect(shade, Offset.Zero, Size(size.width, top))
                                drawRect(shade, Offset(0f, bottom), Size(size.width, (size.height - bottom).coerceAtLeast(0f)))
                                drawRect(shade, Offset(0f, top), Size(left, bottom - top))
                                drawRect(shade, Offset(right, top), Size((size.width - right).coerceAtLeast(0f), bottom - top))
                                drawRect(Color.White, Offset(left, top), Size(right - left, bottom - top), style = Stroke(2.dp.toPx()))
                            }
                        }
                    }
                    Text("Déplacez le cadre blanc ou utilisez les réglages ci-dessous.")
                    Text("Zoom")
                    Slider(value = zoom, onValueChange = { zoom = it }, valueRange = 1f..4f, enabled = !busy)
                    Text("Position horizontale")
                    Slider(value = x, onValueChange = { x = it }, valueRange = -1f..1f, enabled = !busy && moveX > 0)
                    Text("Position verticale")
                    Slider(value = y, onValueChange = { y = it }, valueRange = -1f..1f, enabled = !busy && moveY > 0)
                    TextButton(onClick = { zoom = 1f; x = 0f; y = 0f }, enabled = !busy) { Text("Réinitialiser") }
                    Text("Une nouvelle copie sera créée. L’original et l’animation du GIF sont conservés.",
                        style = MaterialTheme.typography.bodySmall)
                }
                if (busy) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = preview != null && !busy,
                onClick = {
                    busy = true
                    error = null
                    scope.launch {
                        try { onApply(cropper.crop(uri, spec)) }
                        catch (cancelled: CancellationException) { throw cancelled }
                        catch (failure: Exception) { error = failure.message?.takeIf { it.isNotBlank() } ?: "Le recadrage a échoué ; original conservé." }
                        finally { busy = false }
                    }
                },
            ) { Text("Appliquer") }
        },
        dismissButton = { TextButton(onClick = onCancel, enabled = !busy) { Text("Annuler") } },
    )
}
