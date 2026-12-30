package com.kovelyx.app.features.profiles

import com.kovelyx.maintenance.ui.ProfileAura
import com.kovelyx.maintenance.ui.ProfileAuraBrandColor
import com.kovelyx.maintenance.ui.rememberProfileArtworkColors
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import com.kovelyx.app.features.tmdb.originalTmdbImageUrl
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import com.kovelyx.maintenance.ui.ProfileBackgroundScale
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.kovelyx.app.core.ui.KovelyxAsyncImage as AsyncImage
import com.kovelyx.app.core.ui.KovelyxDesktopImageScaling
import com.kovelyx.app.features.membership.MemberAccessRepository
import com.kovelyx.app.features.membership.ProfileBackgroundRepository
import com.kovelyx.app.features.membership.ProfileBackgroundSelection
import com.kovelyx.app.features.membership.resolveProfileBackground

@Composable
fun ProfileBackgroundBackdrop(
    profile: NuvioProfile?,
    modifier: Modifier = Modifier,
) {
    val memberAccess by remember {
        MemberAccessRepository.ensureStarted()
        MemberAccessRepository.access
    }.collectAsStateWithLifecycle()
    val backgroundCatalog by ProfileBackgroundRepository.catalog.collectAsStateWithLifecycle()
    val fallbackColor = remember(profile?.avatarColorHex) {
        profile?.avatarColorHex?.let(::parseHexColor) ?: ProfileAuraBrandColor
    }
    val backgroundSelection = remember(
        profile?.profileBackgroundId,
        profile?.profileBackgroundUrl,
        memberAccess.entitlements,
    ) {
        profile?.let { resolveProfileBackground(it, memberAccess.entitlements) }
    }

    val avatars by AvatarRepository.avatars.collectAsStateWithLifecycle()
    val artwork = remember(profile, avatars, backgroundSelection) {
        when (backgroundSelection) {
            is ProfileBackgroundSelection.Custom -> backgroundSelection.url
            is ProfileBackgroundSelection.Catalog -> null
            null -> profile?.let { current ->
                profileAvatarImageUrl(current, avatars.firstOrNull { it.id == current.avatarId })
            }
        }
    }
    val artworkColors = rememberProfileArtworkColors(artwork, ::profileThumbnail)
    val profileColors = remember(artworkColors, fallbackColor) { artworkColors.ifEmpty { listOf(fallbackColor) } }

    BoxWithConstraints(modifier = modifier) {
        val isPortrait = maxHeight > maxWidth
        LaunchedEffect(backgroundSelection, isPortrait) {
            val selectedId = (backgroundSelection as? ProfileBackgroundSelection.Catalog)?.id
            if (selectedId != null) {
                ProfileBackgroundRepository.loadSelectedAndPreload(selectedId, isPortrait)
            }
        }
        val backgroundModel: Any? = when (backgroundSelection) {
            is ProfileBackgroundSelection.Catalog -> backgroundCatalog
                .firstOrNull { it.id == backgroundSelection.id }
                ?.let { background ->
                    if (isPortrait) {
                        background.portraitImageBytes ?: background.landscapeImageBytes
                    } else {
                        background.landscapeImageBytes
                    }
                }
            is ProfileBackgroundSelection.Custom -> originalTmdbImageUrl(backgroundSelection.url)
            null -> null
        }

        // Also fills the sides of an image that does not have the shape of the screen.
        ProfileAura(colors = profileColors, modifier = Modifier.fillMaxSize())
        if (backgroundModel != null) {
            AsyncImage(
                model = backgroundModel,
                contentDescription = null,
                modifier = Modifier.fillMaxSize(),
                contentScale = ProfileBackgroundScale,
                desktopImageScaling = KovelyxDesktopImageScaling.Disabled,
            )
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.18f)),
            )
        }
    }
}
