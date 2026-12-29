package com.kovelyx.tv.ui.components

import androidx.compose.foundation.Image
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import com.kovelyx.maintenance.ui.AnimatedWordmark
import com.kovelyx.tv.ui.theme.KovelyxTheme
import com.kovelyx.tv.ui.theme.brandWordmarkResource
import com.kovelyx.tv.ui.theme.wordmarkColors

@Composable
fun BrandWordmark(
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
    contentScale: ContentScale = ContentScale.Fit,
    alpha: Float = 1f,
    drawableOverride: Int? = null,
    animated: Boolean = false
) {
    val drawable = drawableOverride ?: KovelyxTheme.currentTheme.brandWordmarkResource
    val painter = painterResource(id = drawable)
    if (animated) {
        AnimatedWordmark(
            painter = painter,
            colors = wordmarkColors(drawable),
            contentDescription = contentDescription,
            modifier = modifier
        )
        return
    }
    Image(
        painter = painter,
        contentDescription = contentDescription,
        modifier = modifier,
        contentScale = contentScale,
        alpha = alpha
    )
}
