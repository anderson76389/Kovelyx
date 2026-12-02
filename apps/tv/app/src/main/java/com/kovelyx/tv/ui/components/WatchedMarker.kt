package com.kovelyx.tv.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.tv.material3.Icon
import com.kovelyx.tv.R
import com.kovelyx.tv.ui.theme.KovelyxTheme
import com.kovelyx.tv.ui.theme.accentBrush

@Composable
fun WatchedMarker(
    modifier: Modifier = Modifier,
    size: Dp = 24.dp,
    iconSize: Dp = 15.dp
) {
    val palette = KovelyxTheme.palette

    Box(
        modifier = modifier
            .size(size)
            .shadow(4.dp, shape = CircleShape, spotColor = Color.Transparent)
            .background(palette.accentBrush(), CircleShape)
            .border(1.dp, Color.White.copy(alpha = 0.25f), CircleShape),
        contentAlignment = Alignment.Center
    ) {
        Icon(
            imageVector = Icons.Rounded.Check,
            tint = palette.onSecondary,
            contentDescription = stringResource(R.string.episodes_cd_watched),
            modifier = Modifier.size(minOf(iconSize, size * 0.68f))
        )
    }
}
