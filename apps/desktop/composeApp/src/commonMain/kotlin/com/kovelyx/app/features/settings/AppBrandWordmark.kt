package com.kovelyx.app.features.settings

import androidx.compose.foundation.Image
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.material3.MaterialTheme
import com.kovelyx.app.core.ui.appTheme
import com.kovelyx.maintenance.ui.AnimatedWordmark
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.jetbrains.compose.resources.painterResource

@Composable
internal fun AppBrandWordmark(
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
    icon: AppIconOption? = null,
    animated: Boolean = false,
) {
    val state by remember {
        AppIconRepository.ensureLoaded()
        AppIconRepository.state
    }.collectAsStateWithLifecycle()
    val painter = painterResource(
        icon?.wordmarkResource ?: MaterialTheme.appTheme.wordmarkResource(state.selected),
    )
    if (animated) {
        AnimatedWordmark(
            painter = painter,
            colors = icon?.wordmarkColors ?: MaterialTheme.appTheme.wordmarkColors(state.selected),
            contentDescription = contentDescription,
            modifier = modifier,
        )
        return
    }
    Image(
        painter = painter,
        contentDescription = contentDescription,
        modifier = modifier,
        contentScale = ContentScale.Fit,
    )
}
