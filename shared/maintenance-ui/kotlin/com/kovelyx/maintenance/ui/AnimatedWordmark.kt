package com.kovelyx.maintenance.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import kotlin.time.TimeMark
import kotlin.time.TimeSource

internal const val WordmarkIntroMillis = 1_200
private const val WordmarkRejoinMillis = 1_500L

// Geometry shared by every app_logo_wordmark*.png (1220 x 250): the K symbol, then the name.
private const val WordmarkAspectRatio = 1220f / 250f
private const val MarkCenter = 260.5f / 1220f
private const val MarkRight = 333f / 1220f
private const val NameStart = 361f / 1220f

private val WordmarkEaseOut = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)
private val WordmarkGlide = CubicBezierEasing(0.65f, 0f, 0.2f, 1f)

/** One step of the logo intro. Offsets are fractions of the logo width. */
internal data class WordmarkFrame(
    val markAlpha: Float,
    val markScale: Float,
    val markOffset: Float,
    val nameReveal: Float,
)

/** The K appears in the centre, glides to its place and uncovers the name. */
internal fun wordmarkFrame(elapsedMillis: Float): WordmarkFrame {
    fun phase(start: Float, end: Float, easing: Easing): Float =
        easing.transform(((elapsedMillis - start) / (end - start)).coerceIn(0f, 1f))

    val appear = phase(0f, 420f, WordmarkEaseOut)
    val glide = phase(380f, 980f, WordmarkGlide)
    return WordmarkFrame(
        markAlpha = phase(0f, 260f, LinearEasing),
        markScale = (0.6f + 0.65f * appear) - 0.25f * glide,
        markOffset = (0.5f - MarkCenter) * (1f - glide),
        nameReveal = phase(520f, WordmarkIntroMillis.toFloat(), WordmarkGlide),
    )
}

/**
 * Two loading screens overlap while a profile opens. They share one start time so the
 * second one continues the intro instead of replaying it on top of the first.
 */
private object WordmarkIntroClock {
    private var start: TimeMark? = null
    private var lastLeft: TimeMark? = null
    private var visible = 0

    fun join(): Float {
        val recentlyLeft = lastLeft?.let { it.elapsedNow().inWholeMilliseconds < WordmarkRejoinMillis } == true
        val current = start?.takeIf { visible > 0 || recentlyLeft }
            ?: TimeSource.Monotonic.markNow().also { start = it }
        return current.elapsedNow().inWholeMilliseconds.coerceIn(0L, WordmarkIntroMillis.toLong()).toFloat()
    }

    fun enter() {
        visible++
    }

    fun leave() {
        visible--
        lastLeft = TimeSource.Monotonic.markNow()
    }
}

/**
 * Kovelyx logo intro, played once and then still. The animated value is only read while
 * drawing, so no frame triggers a recomposition or needs an offscreen layer.
 */
@Composable
internal fun AnimatedWordmark(
    painter: Painter,
    contentDescription: String?,
    modifier: Modifier = Modifier,
) {
    val elapsed = remember { Animatable(WordmarkIntroClock.join()) }
    DisposableEffect(Unit) {
        WordmarkIntroClock.enter()
        onDispose { WordmarkIntroClock.leave() }
    }
    LaunchedEffect(Unit) {
        val remaining = (WordmarkIntroMillis - elapsed.value).toInt()
        elapsed.animateTo(WordmarkIntroMillis.toFloat(), tween(remaining, easing = LinearEasing))
    }
    Spacer(
        modifier = modifier
            .aspectRatio(WordmarkAspectRatio)
            .then(
                if (contentDescription == null) Modifier else Modifier.semantics {
                    this.contentDescription = contentDescription
                    role = Role.Image
                },
            )
            .drawBehind { drawWordmark(painter, wordmarkFrame(elapsed.value)) },
    )
}

private fun DrawScope.drawWordmark(painter: Painter, frame: WordmarkFrame) {
    val width = minOf(size.width, size.height * WordmarkAspectRatio)
    val logo = Size(width, width / WordmarkAspectRatio)
    val origin = Offset((size.width - logo.width) / 2f, (size.height - logo.height) / 2f)
    val markShift = frame.markOffset * logo.width

    withTransform({ translate(origin.x, origin.y) }) {
        if (frame.nameReveal > 0f) {
            val left = maxOf(NameStart * logo.width, MarkRight * logo.width + markShift)
            val right = (NameStart + (1f - NameStart) * frame.nameReveal) * logo.width
            if (right > left) {
                clipRect(left = left, top = 0f, right = right, bottom = logo.height) {
                    withTransform({ translate(left = (frame.nameReveal - 1f) * 0.05f * logo.width) }) {
                        with(painter) { draw(logo, alpha = frame.nameReveal) }
                    }
                }
            }
        }
        withTransform({
            translate(left = markShift)
            scale(frame.markScale, frame.markScale, Offset(MarkCenter * logo.width, logo.height / 2f))
            clipRect(left = 0f, top = 0f, right = NameStart * logo.width, bottom = logo.height)
        }) {
            with(painter) { draw(logo, alpha = frame.markAlpha) }
        }
    }
}
