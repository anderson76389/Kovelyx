package com.kovelyx.maintenance.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/** One bounded decoder, only while the user is previewing a custom background. */
@Composable
internal fun BackgroundPreview(url: String?, image: @Composable (String) -> Unit) {
    if (url.isNullOrBlank()) return
    var selected by remember(url) { mutableStateOf(-1) }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            listOf("PC", "Mobile", "TV").forEachIndexed { index, label ->
                OutlinedButton(onClick = { selected = if (selected == index) -1 else index },
                    contentPadding = PaddingValues(horizontal = 10.dp)) {
                    Text(if (selected == index) "✓ $label" else label)
                }
            }
        }
        if (selected >= 0) {
            val ratio = listOf(16f / 10f, 9f / 19.5f, 16f / 9f)[selected]
            Box(Modifier.widthIn(max = 360.dp).heightIn(max = 190.dp).aspectRatio(ratio)
                .clipToBounds().background(Color.Black), contentAlignment = Alignment.Center) {
                image(url)
            }
        } else Text("Aperçu du fond par écran")
    }
}
