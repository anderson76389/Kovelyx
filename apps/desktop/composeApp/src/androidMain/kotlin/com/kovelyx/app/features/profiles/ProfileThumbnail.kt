package com.kovelyx.app.features.profiles

import androidx.compose.ui.graphics.ImageBitmap
import coil3.PlatformContext

internal actual suspend fun profileThumbnail(context: PlatformContext, source: String): ImageBitmap? =
    com.kovelyx.maintenance.ui.androidProfileThumbnail(context, source)
