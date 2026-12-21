package com.kovelyx.app.features.profiles

import androidx.compose.ui.graphics.ImageBitmap
import coil3.PlatformContext

internal expect suspend fun profileThumbnail(context: PlatformContext, source: String): ImageBitmap?
