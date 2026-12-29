package com.kovelyx.app.features.settings

import com.kovelyx.app.core.ui.AppTheme
import com.kovelyx.maintenance.ui.WordmarkColors
import nuvio.composeapp.generated.resources.*
import org.jetbrains.compose.resources.DrawableResource
import org.jetbrains.compose.resources.StringResource

internal val AppIconOption.labelResource: StringResource
    get() = when (this) {
        AppIconOption.ORIGINAL -> Res.string.settings_appearance_app_icon_original
        AppIconOption.ARCTIC_BLUE -> Res.string.settings_appearance_app_icon_arctic_blue
        AppIconOption.EMERALD -> Res.string.settings_appearance_app_icon_emerald
        AppIconOption.ROSE_GOLD -> Res.string.settings_appearance_app_icon_rose_gold
        AppIconOption.COPPER -> Res.string.settings_appearance_app_icon_copper
        AppIconOption.GRAPHITE -> Res.string.settings_appearance_app_icon_graphite
    }

internal val AppIconOption.previewResource: DrawableResource
    get() = when (this) {
        AppIconOption.ORIGINAL -> Res.drawable.app_icon_original
        AppIconOption.ARCTIC_BLUE -> Res.drawable.app_icon_arctic_blue
        AppIconOption.EMERALD -> Res.drawable.app_icon_emerald
        AppIconOption.ROSE_GOLD -> Res.drawable.app_icon_rose_gold
        AppIconOption.COPPER -> Res.drawable.app_icon_copper
        AppIconOption.GRAPHITE -> Res.drawable.app_icon_graphite
    }

internal val AppIconOption.wordmarkResource: DrawableResource
    get() = when (this) {
        AppIconOption.ORIGINAL -> Res.drawable.app_logo_wordmark_original
        AppIconOption.ARCTIC_BLUE -> Res.drawable.app_logo_wordmark_arctic_blue
        AppIconOption.EMERALD -> Res.drawable.app_logo_wordmark_emerald
        AppIconOption.ROSE_GOLD -> Res.drawable.app_logo_wordmark_rose_gold
        AppIconOption.COPPER -> Res.drawable.app_logo_wordmark_copper
        AppIconOption.GRAPHITE -> Res.drawable.app_logo_wordmark_graphite
    }


internal val AppIconOption.transparentPreviewResource: DrawableResource
    get() = when (this) {
        AppIconOption.ORIGINAL -> Res.drawable.app_icon_original_transparent
        AppIconOption.ARCTIC_BLUE -> Res.drawable.app_icon_arctic_blue_transparent
        AppIconOption.EMERALD -> Res.drawable.app_icon_emerald_transparent
        AppIconOption.ROSE_GOLD -> Res.drawable.app_icon_rose_gold_transparent
        AppIconOption.COPPER -> Res.drawable.app_icon_copper_transparent
        AppIconOption.GRAPHITE -> Res.drawable.app_icon_graphite_transparent
    }

/** Colours of the matching wordmark, for the launch animation. */
internal val AppIconOption.wordmarkColors: WordmarkColors
    get() = when (this) {
        AppIconOption.ORIGINAL -> WordmarkColors.ORIGINAL
        AppIconOption.ARCTIC_BLUE -> WordmarkColors.ARCTIC_BLUE
        AppIconOption.EMERALD -> WordmarkColors.EMERALD
        AppIconOption.ROSE_GOLD -> WordmarkColors.ROSE_GOLD
        AppIconOption.COPPER -> WordmarkColors.COPPER
        AppIconOption.GRAPHITE -> WordmarkColors.GRAPHITE
    }

internal fun AppTheme.wordmarkColors(fallback: AppIconOption): WordmarkColors =
    when (this) {
        AppTheme.GOLD -> WordmarkColors.GOLD
        AppTheme.JADE -> WordmarkColors.EMERALD
        AppTheme.ROSE_GOLD -> WordmarkColors.ROSE_GOLD
        AppTheme.ARCTIC_BLUE -> WordmarkColors.ARCTIC_BLUE
        AppTheme.GRAPHITE -> WordmarkColors.GRAPHITE
        else -> fallback.wordmarkColors
    }

internal fun AppTheme.wordmarkResource(fallback: AppIconOption): DrawableResource =
    when (this) {
        AppTheme.GOLD -> Res.drawable.app_logo_wordmark_gold
        AppTheme.JADE -> AppIconOption.EMERALD.wordmarkResource
        AppTheme.ROSE_GOLD -> AppIconOption.ROSE_GOLD.wordmarkResource
        AppTheme.ARCTIC_BLUE -> AppIconOption.ARCTIC_BLUE.wordmarkResource
        AppTheme.GRAPHITE -> AppIconOption.GRAPHITE.wordmarkResource
        else -> fallback.wordmarkResource
    }
