package com.kovelyx.maintenance.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Spacer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import kotlin.math.roundToInt

/** Kovelyx violet, shown while no profile is known yet. */
internal val ProfileAuraBrandColor = Color(0xFF7B4DEB)

// White names stay readable over the brightest spot.
private const val BrightestTone = 0.17f
private const val BrightestGrey = 0.07f
private const val NeutralSaturation = 0.12f
private const val AuraPixels = 192

/**
 * Backdrop made of the colours of a profile picture or GIF. The gradients are painted once in
 * a small image, so a still screen only costs one stretched image per frame, even full screen.
 */
@Composable
internal fun ProfileAura(colors: List<Color>, modifier: Modifier = Modifier) {
    val target = remember(colors) { profileAuraTones(colors) }
    var from by remember { mutableStateOf(target) }
    var to by remember { mutableStateOf(target) }
    val progress = remember { Animatable(1f) }
    LaunchedEffect(target) {
        if (target == to) return@LaunchedEffect
        // Leave from what is on screen when profiles are crossed quickly.
        val shown = progress.value
        from = from.zip(to) { before, after -> lerp(before, after, shown) }
        to = target
        progress.snapTo(0f)
        progress.animateTo(1f, tween(durationMillis = 520))
    }
    Spacer(
        modifier.drawWithCache {
            val before = if (from == to) null else auraImage(from, size)
            val after = auraImage(to, size)
            val area = IntSize(size.width.roundToInt(), size.height.roundToInt())
            onDrawBehind {
                val shown = progress.value
                if (before != null && shown < 1f) {
                    drawImage(before, dstSize = area, filterQuality = FilterQuality.Low)
                }
                drawImage(
                    image = after,
                    dstSize = area,
                    alpha = if (before == null) 1f else shown,
                    filterQuality = FilterQuality.Low,
                )
            }
        },
    )
}

private fun auraImage(tones: List<Color>, size: Size): ImageBitmap {
    val ratio = AuraPixels / maxOf(size.width, size.height, 1f)
    val width = (size.width * ratio).roundToInt().coerceAtLeast(1)
    val height = (size.height * ratio).roundToInt().coerceAtLeast(1)
    val image = ImageBitmap(width, height)
    CanvasDrawScope().draw(
        density = Density(1f),
        layoutDirection = LayoutDirection.Ltr,
        canvas = Canvas(image),
        size = Size(width.toFloat(), height.toFloat()),
    ) { drawAura(tones) }
    return image
}

private fun DrawScope.drawAura(tones: List<Color>) {
    val (first, second, third) = tones
    drawRect(Brush.verticalGradient(listOf(lerp(Color.Black, first, 0.34f), lerp(Color.Black, third, 0.2f))))
    glow(first, 0.95f, 0.1f, 0.06f, 0.78f)
    glow(second, 0.9f, 0.95f, 0.16f, 0.62f)
    glow(third, 0.8f, 0.7f, 1.08f, 0.62f)
    glow(first, 0.5f, 0.02f, 1f, 0.48f)
    // The logo, the names and the pictures sit here.
    glow(Color.Black, 0.42f, 0.5f, 0.5f, 0.4f)
}

private fun DrawScope.glow(color: Color, alpha: Float, x: Float, y: Float, radius: Float) = drawRect(
    Brush.radialGradient(
        0f to color.copy(alpha = alpha),
        0.3f to color.copy(alpha = alpha * 0.72f),
        0.65f to color.copy(alpha = alpha * 0.22f),
        1f to color.copy(alpha = 0f),
        center = Offset(size.width * x, size.height * y),
        radius = size.maxDimension * radius,
    ),
)

/** Three tones. Neighbouring hues complete a picture that has fewer colours. */
internal fun profileAuraTones(colors: List<Color>): List<Color> {
    // Greys would only dull a picture that has real colours.
    val palette = colors.filter { it.toHsv().second >= NeutralSaturation }.ifEmpty { colors }
    val first = palette.firstOrNull() ?: ProfileAuraBrandColor
    val second = palette.getOrNull(1) ?: first.turnHue(34f)
    val third = palette.getOrNull(2) ?: first.turnHue(-30f)
    return listOf(first, second, third).map { it.backdropTone() }
}

private fun Color.turnHue(degrees: Float): Color {
    val (hue, saturation, value) = toHsv()
    return Color.hsv((hue + degrees + 360f) % 360f, saturation, value)
}

private fun Color.backdropTone(): Color {
    val (hue, saturation, value) = toHsv()
    val vivid = if (saturation < NeutralSaturation) saturation else (saturation * 1.3f).coerceAtMost(0.9f)
    val limit = if (saturation < NeutralSaturation) BrightestGrey else BrightestTone
    var tone = Color.hsv(hue, vivid, value.coerceAtLeast(0.55f))
    while (tone.luminance() > limit) tone = lerp(tone, Color.Black, 0.08f)
    return Color(tone.red, tone.green, tone.blue)
}

private fun Color.toHsv(): Triple<Float, Float, Float> {
    val high = maxOf(red, green, blue)
    val chroma = high - minOf(red, green, blue)
    val hue = when {
        chroma == 0f -> 0f
        high == red -> 60f * ((green - blue) / chroma)
        high == green -> 60f * ((blue - red) / chroma + 2f)
        else -> 60f * ((red - green) / chroma + 4f)
    }
    return Triple((hue + 360f) % 360f, if (high == 0f) 0f else chroma / high, high)
}
