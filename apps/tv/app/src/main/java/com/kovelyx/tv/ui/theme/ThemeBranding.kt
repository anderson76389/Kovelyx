package com.kovelyx.tv.ui.theme

import androidx.annotation.DrawableRes
import com.kovelyx.tv.R
import com.kovelyx.maintenance.ui.WordmarkColors
import com.kovelyx.tv.domain.model.AppTheme

@get:DrawableRes
val AppTheme.brandWordmarkResource: Int
    get() = when (this) {
        AppTheme.GOLD -> R.drawable.app_logo_wordmark_gold
        AppTheme.JADE -> R.drawable.app_logo_wordmark_jade
        AppTheme.ROSE_GOLD -> R.drawable.app_logo_wordmark_rose_gold
        AppTheme.ARCTIC_BLUE -> R.drawable.app_logo_wordmark_arctic_blue
        AppTheme.GRAPHITE -> R.drawable.app_logo_wordmark_graphite
        else -> R.drawable.app_logo_wordmark
    }

/** Colours of a wordmark image, for the launch animation. */
internal fun wordmarkColors(@DrawableRes wordmark: Int): WordmarkColors = when (wordmark) {
    R.drawable.app_logo_wordmark_gold -> WordmarkColors.GOLD
    R.drawable.app_logo_wordmark_jade -> WordmarkColors.EMERALD
    R.drawable.app_logo_wordmark_rose_gold -> WordmarkColors.ROSE_GOLD
    R.drawable.app_logo_wordmark_arctic_blue -> WordmarkColors.ARCTIC_BLUE
    R.drawable.app_logo_wordmark_graphite -> WordmarkColors.GRAPHITE
    else -> WordmarkColors.ORIGINAL
}
