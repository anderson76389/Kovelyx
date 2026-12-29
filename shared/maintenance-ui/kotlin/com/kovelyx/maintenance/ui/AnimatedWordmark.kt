package com.kovelyx.maintenance.ui

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import kotlin.coroutines.coroutineContext
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

/*
 * The launch animation follows the choreography of Nuvio's splash.json (GPL-3.0): the symbol
 * opens large, splits into three spinning arcs, closes, slides left and draws a wave that
 * swells into the letters. The Kovelyx shapes and drawing code are our own.
 */
private const val HoldMillis = 350f
private const val FramesPerMillis = 60f / 1000f
internal const val WordmarkIntroFrames = 72f
private const val WordmarkIntroMillis = HoldMillis + WordmarkIntroFrames / FramesPerMillis

// A busy start-up may skip frames. The intro then waits instead of jumping ahead.
private const val LongestStepMillis = 34f

/** Played at launch and again for each chosen profile. Every loading screen reads the same position. */
internal object WordmarkIntro {
    private var elapsed by mutableFloatStateOf(0f)
    private var visible by mutableIntStateOf(0)
    private var lastFrame = 0L

    /** Changes with each replay, so that a logo already on screen moves again. */
    var round by mutableIntStateOf(0)
        private set

    /** The logo is a little smaller after a profile choice than at launch. */
    val afterProfileChoice: Boolean get() = round > 0

    val finished: Boolean by derivedStateOf { elapsed >= WordmarkIntroMillis }

    /** True while a loading screen is still showing the intro. */
    val playing: Boolean by derivedStateOf { visible > 0 && !finished }

    val frame: Float get() = ((elapsed - HoldMillis) * FramesPerMillis).coerceIn(0f, WordmarkIntroFrames)

    /** The person has just chosen a profile. */
    fun replay() {
        elapsed = 0f
        round++
    }

    fun enter() {
        visible++
    }

    fun leave() {
        visible--
    }

    fun finish() {
        elapsed = WordmarkIntroMillis
    }

    suspend fun play() {
        if (coroutineContext[MotionDurationScale]?.scaleFactor == 0f) finish()
        lastFrame = 0L
        while (!finished) {
            withFrameNanos { now ->
                if (lastFrame != 0L && now > lastFrame) {
                    elapsed += ((now - lastFrame) / 1_000_000f).coerceAtMost(LongestStepMillis)
                }
                if (now > lastFrame) lastFrame = now
            }
        }
    }
}

/**
 * Kovelyx launch animation, then the still logo. The position is only read while drawing,
 * so no frame triggers a recomposition or needs an offscreen layer.
 */
@Composable
internal fun AnimatedWordmark(
    painter: Painter,
    colors: WordmarkColors,
    contentDescription: String?,
    modifier: Modifier = Modifier,
) {
    val drawing = remember(colors) { WordmarkDrawing(colors) }
    DisposableEffect(Unit) {
        WordmarkIntro.enter()
        onDispose { WordmarkIntro.leave() }
    }
    LaunchedEffect(WordmarkIntro.round) { WordmarkIntro.play() }
    Spacer(
        modifier = modifier
            .aspectRatio(WordmarkShapes.WIDTH / WordmarkShapes.HEIGHT)
            .then(
                if (contentDescription == null) Modifier else Modifier.semantics {
                    this.contentDescription = contentDescription
                    role = Role.Image
                },
            )
            .drawBehind {
                val unit = minOf(size.width / WordmarkShapes.WIDTH, size.height / WordmarkShapes.HEIGHT)
                val left = (size.width - WordmarkShapes.WIDTH * unit) / 2f
                val top = (size.height - WordmarkShapes.HEIGHT * unit) / 2f
                withTransform({
                    translate(left, top)
                    scale(unit, unit, Offset.Zero)
                }) {
                    if (WordmarkIntro.finished) {
                        with(painter) { draw(Size(WordmarkShapes.WIDTH, WordmarkShapes.HEIGHT)) }
                    } else {
                        with(drawing) { draw(WordmarkIntro.frame) }
                    }
                }
            },
    )
}

/** Linear keyframes: frame, value, frame, value... */
internal class Keyframes(private vararg val values: Float) {
    fun at(frame: Float): Float {
        if (frame <= values[0]) return values[1]
        for (i in 2 until values.size step 2) {
            if (frame <= values[i]) {
                val t = (frame - values[i - 2]) / (values[i] - values[i - 2])
                return values[i - 1] + (values[i + 1] - values[i - 1]) * t
            }
        }
        return values.last()
    }
}

internal object WordmarkMotion {
    /** Symbol size, 1 being its place in the finished logo. */
    val symbolScale = Keyframes(
        0f, 3.25f, 2f, 3.22f, 4f, 3.16f, 6f, 3.07f, 8f, 2.9f, 10f, 2.68f, 12f, 2.46f, 14f, 2.27f, 16f, 2.06f,
        18f, 1.86f, 20f, 1.68f, 22f, 1.55f, 24f, 1.5f, 27f, 1.47f, 31f, 1.34f, 36f, 1.17f, 41f, 1.04f,
        43f, 1f, 45f, 0.99f, 53f, 1f,
    )
    val symbolRotation = Keyframes(
        0f, 0f, 2f, -1.5f, 4f, -5.2f, 7f, -12.5f, 9f, -16.9f, 12f, -20f, 14f, -17.7f, 16f, -12.1f, 18f, -5.5f,
        20f, 0.1f, 22f, 2.4f, 24f, 1.1f, 26f, -1.4f, 28f, -2.8f, 30f, -2f, 33f, 0.5f, 36f, 2f, 41f, 1.3f, 48f, 0f,
    )

    /** 0: centred, 1: at the left of the name. */
    val symbolTravel = Keyframes(
        24f, 0f, 28f, -0.03f, 30f, 0.02f, 31f, 0.066f, 32f, 0.13f, 33f, 0.23f, 35f, 0.45f, 36f, 0.55f, 38f, 0.7f,
        41f, 0.893f, 43f, 0.986f, 45f, 1.023f, 48f, 1.02f, 54f, 1.004f, 56f, 1f,
    )

    /** 0: the K, 1: three arcs. */
    val split = Keyframes(
        2f, 0f, 4f, 0.06f, 6f, 0.25f, 8f, 0.55f, 10f, 0.85f, 12f, 1f, 14f, 0.97f, 16f, 0.8f, 18f, 0.52f, 20f, 0.24f,
        22f, 0.05f, 24f, 0f,
    )
    val nameOffset = Keyframes(31f, 290f, 32f, 266f, 33f, 232f, 35f, 151f, 36f, 115f, 38f, 68f, 40f, 32f, 42f, 7f, 44f, -1f, 48f, 0f)
    val nameWidth = Keyframes(31f, 0.61f, 33f, 0.65f, 35f, 0.75f, 37f, 0.86f, 39f, 0.96f, 41f, 1f)

    private const val PEN_START = 31f
    private const val PEN_PER_LETTER = 3f

    /** Number of letters already crossed by the line. */
    fun pen(frame: Float): Float = (frame - PEN_START) / PEN_PER_LETTER

    /** Growth of one letter from the line, 0 to 1. */
    fun growth(frame: Float, letter: Int): Float {
        val t = ((frame - letterStart(letter)) / 9f).coerceIn(0f, 1f)
        return t * t * (3f - 2f * t)
    }

    /** The short stretch when a letter lands. */
    fun bounce(frame: Float, letter: Int): Float {
        val t = ((frame - letterStart(letter) - 6f) / 12f).coerceIn(0f, 1f)
        return 1f + 0.065f * sin(PI.toFloat() * t)
    }

    private fun letterStart(letter: Int) = PEN_START + PEN_PER_LETTER * (letter + 1) + 0.5f
}

private class WordmarkDrawing(private val colors: WordmarkColors) {
    private val path = Path()
    private val light = lerp(colors.start, Color.White, 0.75f)
    private val fills = listOf(
        ribbonFill(lerp(colors.start, Color.White, 0.27f), colors.end),
        ribbonFill(colors.start, lerp(colors.end, Color.Black, 0.1f)),
        ribbonFill(lerp(colors.start, Color.White, 0.13f), colors.end),
    )

    private fun ribbonFill(top: Color, bottom: Color) = Brush.verticalGradient(
        colors = listOf(top, bottom),
        startY = WordmarkShapes.GRADIENT_TOP,
        endY = WordmarkShapes.GRADIENT_BOTTOM,
    )

    fun DrawScope.draw(frame: Float) {
        drawName(frame)
        drawSymbol(frame)
    }

    private fun DrawScope.drawSymbol(frame: Float) {
        val split = WordmarkMotion.split.at(frame)
        val scale = WordmarkMotion.symbolScale.at(frame)
        val pivot = Offset(WordmarkShapes.SYMBOL_X, WordmarkShapes.SYMBOL_Y)
        withTransform({
            val travel = WordmarkMotion.symbolTravel.at(frame)
            translate(left = (WordmarkShapes.WIDTH / 2f - WordmarkShapes.SYMBOL_X) * (1f - travel))
            rotate(WordmarkMotion.symbolRotation.at(frame), pivot)
            scale(scale, scale, pivot)
        }) {
            WordmarkShapes.ribbons.forEachIndexed { index, ribbon ->
                path.rewind()
                path.addOutline(ribbon.solid.size) { i ->
                    ribbon.solid[i] + (ribbon.arc[i] - ribbon.solid[i]) * split
                }
                drawPath(path, fills[index])
            }
            drawPlay(WordmarkShapes.play, split, light, 1f)
            drawPlay(WordmarkShapes.playCore, split, colors.end, (1f - split * 2f).coerceIn(0f, 1f))
        }
    }

    /** The small triangle moves to the centre of the arcs and shrinks a little. */
    private fun DrawScope.drawPlay(shape: FloatArray, split: Float, color: Color, alpha: Float) {
        if (alpha == 0f) return
        val centreX = (WordmarkShapes.play[0] + WordmarkShapes.play[2] + WordmarkShapes.play[4]) / 3f
        val centreY = (WordmarkShapes.play[1] + WordmarkShapes.play[3] + WordmarkShapes.play[5]) / 3f
        val size = 1f - 0.25f * split
        val x = centreX + (WordmarkShapes.SYMBOL_X - centreX) * split
        val y = centreY + (WordmarkShapes.SYMBOL_Y - centreY) * split
        path.rewind()
        path.addOutline(shape.size) { i ->
            if (i % 2 == 0) x + (shape[i] - centreX) * size else y + (shape[i] - centreY) * size
        }
        drawPath(path, color, alpha)
    }

    private fun DrawScope.drawName(frame: Float) {
        val pen = WordmarkMotion.pen(frame)
        if (pen <= 0f) return
        val letters = WordmarkShapes.letters
        val width = WordmarkMotion.nameWidth.at(frame)
        withTransform({
            translate(left = WordmarkMotion.nameOffset.at(frame))
            scale(width, 1f, Offset(WordmarkShapes.WIDTH / 2f, WordmarkShapes.SYMBOL_Y))
        }) {
            val drawn = pen.toInt().coerceAtMost(letters.size)
            val edge = if (drawn == letters.size) WordmarkShapes.WIDTH else {
                cell(drawn) + (cell(drawn + 1) - cell(drawn)) * (pen - drawn)
            }
            clipRect(left = 0f, top = -WordmarkShapes.HEIGHT, right = edge, bottom = WordmarkShapes.HEIGHT * 2f) {
                for (index in 0..minOf(drawn, letters.lastIndex)) drawLetter(frame, index)
            }
        }
    }

    /** Left limit of a letter's share of the line. Neighbouring shares touch. */
    private fun cell(index: Int): Float {
        val letters = WordmarkShapes.letters
        return when (index) {
            0 -> letters.first().left
            letters.size -> letters.last().right
            else -> (letters[index - 1].right + letters[index].left) / 2f
        }
    }

    private fun DrawScope.drawLetter(frame: Float, index: Int) {
        val letter = WordmarkShapes.letters[index]
        val growth = WordmarkMotion.growth(frame, index)
        val bounce = WordmarkMotion.bounce(frame, index)
        val left = cell(index)
        val right = cell(index + 1)
        val fixedEdge = if (index % 2 == 0) LETTER_BOTTOM else LETTER_TOP
        path.rewind()
        path.fillType = PathFillType.EvenOdd
        for (contour in letter.contours) {
            var y = 0f
            var x = 0f
            path.addOutline(contour.size) { i ->
                if (i % 2 == 0) {
                    val across = (contour[i] - letter.left) / (letter.right - letter.left)
                    val depth = (contour[i + 1] - LETTER_TOP) / (LETTER_BOTTOM - LETTER_TOP) - 0.5f
                    val angle = PI.toFloat() * (index + across)
                    val slope = -LINE_WAVE * PI.toFloat() / (right - left) * cos(angle)
                    val normal = LINE_THICKNESS * depth / sqrt(1f + slope * slope)
                    val lineX = left + (right - left) * across - slope * normal
                    val lineY = WordmarkShapes.SYMBOL_Y - LINE_WAVE * sin(angle) + normal
                    x = lineX + (contour[i] - lineX) * growth
                    y = lineY + (contour[i + 1] - lineY) * growth
                    x
                } else {
                    fixedEdge + (y - fixedEdge) * bounce
                }
            }
        }
        drawPath(path, colors.ink)
        path.fillType = PathFillType.NonZero
    }

    private inline fun Path.addOutline(size: Int, value: (Int) -> Float) {
        for (i in 0 until size step 2) {
            val x = value(i)
            val y = value(i + 1)
            if (i == 0) moveTo(x, y) else lineTo(x, y)
        }
        close()
    }

    private companion object {
        const val LETTER_TOP = 66.5f
        const val LETTER_BOTTOM = 166.4f
        const val LINE_WAVE = 34f
        const val LINE_THICKNESS = 7f
    }
}
