package com.kovelyx.app.features.profiles

import androidx.compose.ui.graphics.ImageBitmap
import coil3.PlatformContext
import androidx.compose.ui.graphics.asComposeImageBitmap
import coil3.BitmapImage
import coil3.SingletonImageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult

internal actual suspend fun profileThumbnail(context: PlatformContext, source: String): ImageBitmap? {
    val request = ImageRequest.Builder(context).data(source).size(64, 64).build()
    val result = SingletonImageLoader.get(context).execute(request) as? SuccessResult ?: return null
    return (result.image as? BitmapImage)?.bitmap?.asComposeImageBitmap()
}
