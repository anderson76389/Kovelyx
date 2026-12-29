package com.kovelyx.tv.ui.components

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import com.kovelyx.maintenance.ui.ProfileAura
import com.kovelyx.maintenance.ui.ProfileBackgroundScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import coil3.request.ImageRequest
import coil3.request.crossfade
import com.kovelyx.maintenance.ui.WordmarkIntro
import com.kovelyx.tv.R
import com.kovelyx.tv.ui.theme.KovelyxTheme

@Composable
fun StartupSplashScreen(
    profileColorHex: String?,
    profileBackgroundUrl: String?,
    backgroundCacheKey: String? = null,
    skipGradient: Boolean = false,
    brandWordmarkRes: Int? = null,
    modifier: Modifier = Modifier
) {
    // One colour of the profile, or several taken from its picture and separated by commas.
    val profileColors = remember(profileColorHex) {
        profileColorHex.orEmpty().split(',').mapNotNull { hex ->
            runCatching { Color(android.graphics.Color.parseColor(hex.trim())) }.getOrNull()
        }
    }

    Box(modifier = modifier.fillMaxSize().background(Color.Black)) {
        if (!skipGradient) ProfileAura(colors = profileColors, modifier = Modifier.fillMaxSize())
        if (!profileBackgroundUrl.isNullOrBlank()) {
            val imageData: Any = if (profileBackgroundUrl.startsWith("file:")) {
                java.io.File(java.net.URI(profileBackgroundUrl))
            } else {
                profileBackgroundUrl
            }
            val request = ImageRequest.Builder(LocalContext.current)
                .data(imageData)
                .crossfade(false)
            if (backgroundCacheKey != null) {
                request.memoryCacheKey(backgroundCacheKey)
                    .diskCacheKey(backgroundCacheKey)
                    .placeholderMemoryCacheKey(backgroundCacheKey)
            }
            AsyncImage(
                model = request.build(),
                contentDescription = null,
                modifier = Modifier.fillMaxSize(),
                contentScale = ProfileBackgroundScale
            )
        }

        // Le logo est centré sur l'écran lui-même. L'ancien Column centrait
        // logo + espacement + indicateur, déplaçant visuellement le logo vers le haut.
        BrandWordmark(
            modifier = Modifier.align(Alignment.Center).height(if (WordmarkIntro.afterProfileChoice) 58.dp else 70.dp),
            contentDescription = stringResource(R.string.cd_nuvio_logo),
            drawableOverride = brandWordmarkRes,
            animated = true
        )
        // The indicator only appears once the launch animation is over.
        val introFinished = WordmarkIntro.finished
        val indicatorAlpha by animateFloatAsState(
            targetValue = if (introFinished) 1f else 0f,
            animationSpec = tween(400),
            label = "startupIndicator"
        )
        if (introFinished) {
            LoadingIndicator(
                modifier = Modifier
                    .align(Alignment.Center)
                    .offset(y = 90.dp)
                    .size(KovelyxTheme.spacing.xxxl)
                    .graphicsLayer { alpha = indicatorAlpha }
            )
        }
    }
}
