package com.kovelyx.app.features.profiles

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import com.kovelyx.app.core.ui.KovelyxAsyncImage as AsyncImage
import com.kovelyx.cloud.media.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/** Preview and save a separate file. Cancel leaves the profile and source unchanged. */
@Composable
internal fun ProfileCropDialog(
    uri: String,
    background: Boolean,
    files: ProfileCropFiles,
    onDismiss: () -> Unit,
    onCropped: (String) -> Unit,
) {
    var imageSize by remember(uri) { mutableStateOf<CropSize?>(null) }
    var ratio by remember(uri,background) { mutableStateOf(if(background) 16f/9f else 1f) }
    var zoom by remember(uri) { mutableStateOf(1f) }
    var x by remember(uri) { mutableStateOf(.5f) }
    var y by remember(uri) { mutableStateOf(.5f) }
    var busy by remember { mutableStateOf(false) }
    var error by remember(uri) { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(uri) {
        try { imageSize = files.dimensions(uri) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { error = e.message ?: "Image indisponible." }
    }
    val sourceSize = imageSize
    val rect = sourceSize?.let { profileCropRect(it,ratio,zoom,x,y) }
    AlertDialog(
        onDismissRequest = { if(!busy) onDismiss() },
        title = { Text(if(background) "Recadrer le fond" else "Recadrer la photo ou le GIF") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if(sourceSize != null && rect != null) {
                    if(background) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FilterChip(selected = ratio > 1f, onClick = { ratio = 16f/9f }, enabled = !busy, label = { Text("Paysage") })
                            FilterChip(selected = ratio < 1f, onClick = { ratio = 9f/16f }, enabled = !busy, label = { Text("Portrait") })
                        }
                    }
                    Box(Modifier.align(Alignment.CenterHorizontally)
                        .widthIn(max = if(ratio < 1f) 158.dp else 320.dp).fillMaxWidth()
                        .aspectRatio(ratio).clipToBounds().background(MaterialTheme.colorScheme.surfaceVariant)) {
                        AsyncImage(
                            model = uri,
                            contentDescription = "Aperçu du recadrage",
                            contentScale = ContentScale.FillBounds,
                            modifier = Modifier.fillMaxSize().graphicsLayer {
                                scaleX = sourceSize.width.toFloat()/rect.width
                                scaleY = sourceSize.height.toFloat()/rect.height
                                translationX = size.width*((scaleX-1f)/2f-rect.left.toFloat()/rect.width)
                                translationY = size.height*((scaleY-1f)/2f-rect.top.toFloat()/rect.height)
                            },
                        )
                    }
                    Text("Zoom")
                    Slider(value = zoom,onValueChange = { zoom = it },valueRange = 1f..4f,enabled = !busy)
                    Text("Position horizontale")
                    Slider(value = x,onValueChange = { x = it },enabled = !busy && rect.width < sourceSize.width)
                    Text("Position verticale")
                    Slider(value = y,onValueChange = { y = it },enabled = !busy && rect.height < sourceSize.height)
                    TextButton(onClick = { zoom=1f;x=.5f;y=.5f;ratio=if(background)16f/9f else 1f },enabled = !busy) {
                        Text("Réinitialiser")
                    }
                    Text("Une nouvelle copie est créée ; les GIF gardent leur animation.",style = MaterialTheme.typography.bodySmall)
                } else if(error == null) {
                    CircularProgressIndicator(Modifier.align(Alignment.CenterHorizontally))
                }
                error?.let { Text(it,color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            Button(enabled = rect != null && !busy, onClick = {
                val selected = rect ?: return@Button
                busy = true
                error = null
                scope.launch {
                    try { onCropped(files.crop(uri,selected)) }
                    catch(e: CancellationException) { throw e }
                    catch(e: Exception) { error=e.message ?: "Recadrage impossible." }
                    finally { busy=false }
                }
            }) { Text(if(busy) "Recadrage..." else "Appliquer") }
        },
        dismissButton = { TextButton(enabled = !busy,onClick = onDismiss) { Text("Annuler") } },
    )
}
