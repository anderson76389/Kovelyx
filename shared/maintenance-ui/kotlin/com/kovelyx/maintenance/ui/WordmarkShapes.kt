package com.kovelyx.maintenance.ui

import androidx.compose.ui.graphics.Color
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.sin

/** Colours of one app_logo_wordmark*.png, see scripts/generate-compose-brand.py. */
internal enum class WordmarkColors(val start: Color, val end: Color, val ink: Color = Color(0xFFFBF9FF)) {
    ORIGINAL(Color(0xFFB277FF), Color(0xFF643DDC)),
    ARCTIC_BLUE(Color(0xFF38CEFB), Color(0xFF2E53E7)),
    EMERALD(Color(0xFF4BEB94), Color(0xFF01A777)),
    ROSE_GOLD(Color(0xFFF467D8), Color(0xFFFF9C7A)),
    COPPER(Color(0xFFE76140), Color(0xFFFFB85B)),
    GRAPHITE(Color(0xFFF4F4F9), Color(0xFF777D8E)),
    GOLD(Color(0xFFFFDA86), Color(0xFFCE8846), ink = Color(0xFFF4E2B3)),
}

/**
 * Outlines of the Kovelyx logo, in the units of the 1220 x 250 wordmark images.
 * The K coordinates are the ones used to generate those images.
 */
internal object WordmarkShapes {
    const val WIDTH = 1220f
    const val HEIGHT = 250f
    const val SYMBOL_X = 260.5f
    const val SYMBOL_Y = 125f
    const val GRADIENT_TOP = 9f
    const val GRADIENT_BOTTOM = 233f

    /** The three ribbons of the K, clockwise like their arcs, each with the arc it becomes while the symbol spins. */
    val ribbons = listOf(
        Ribbon(symbol(174, 106, 189, 126, 189, 431, 139, 416, 116, 402, 104, 371, 104, 135, 118, 99, 138, 97), 165f),
        Ribbon(symbol(188, 232, 339, 109, 364, 98, 391, 108, 411, 125, 429, 152, 410, 180, 242, 308, 188, 283), -75f),
        Ribbon(symbol(187, 244, 411, 344, 433, 367, 418, 397, 399, 414, 369, 427, 345, 418, 188, 334), 45f),
    )
    val play = symbol(187, 218, 270, 264, 188, 322)
    val playCore = symbol(192, 239, 241, 266, 192, 302)

    val letters = listOf(
        Letter(
            floatArrayOf(
                390.1f, 68.3f, 414.9f, 68.3f, 414.9f, 103.4f, 450.7f, 68.3f, 479.5f, 68.3f, 433.2f, 113.8f,
                484.3f, 164.5f, 453.2f, 164.5f, 414.9f, 126.6f, 414.9f, 164.5f, 390.1f, 164.5f,
            ),
        ),
        Letter(ellipse(530.1f, 116.5f, 49.5f, 50f), ellipse(530.1f, 116.5f, 23.9f, 32f)),
        Letter(
            floatArrayOf(
                583.7f, 68.3f, 608.7f, 68.3f, 634.2f, 139.3f, 659.6f, 68.3f, 684.6f, 68.3f, 648.9f, 164.5f,
                619.4f, 164.5f,
            ),
        ),
        Letter(
            floatArrayOf(
                697.3f, 68.3f, 764.3f, 68.3f, 764.3f, 87f, 722.1f, 87f, 722.1f, 104.9f, 761.8f, 104.9f,
                761.8f, 123.7f, 722.1f, 123.7f, 722.1f, 145.7f, 765.7f, 145.7f, 765.7f, 164.5f, 697.3f, 164.5f,
            ),
        ),
        Letter(
            floatArrayOf(
                787.5f, 68.3f, 812.3f, 68.3f, 812.3f, 145.7f, 855.9f, 145.7f, 855.9f, 164.5f, 787.5f, 164.5f,
            ),
        ),
        Letter(
            floatArrayOf(
                837.1f, 68.3f, 864.2f, 68.3f, 886.1f, 102.6f, 908f, 68.3f, 935.2f, 68.3f, 898.6f, 124f,
                898.6f, 164.5f, 873.8f, 164.5f, 873.8f, 124f,
            ),
        ),
        Letter(
            floatArrayOf(
                1000.2f, 115.4f, 1033.6f, 164.5f, 1007.8f, 164.5f, 985.3f, 131.6f, 963f, 164.5f, 937f, 164.5f,
                970.4f, 115.4f, 938.3f, 68.3f, 964.2f, 68.3f, 985.3f, 99.3f, 1006.3f, 68.3f, 1032.3f, 68.3f,
            ),
        ),
    )

    class Ribbon(outline: FloatArray, arcAngle: Float) {
        val solid = resample(outline, RIBBON_POINTS)
        val arc = alignTo(solid, resample(taperedArc(arcAngle), RIBBON_POINTS))
    }

    class Letter(vararg outlines: FloatArray) {
        val contours = outlines.map { subdivide(it, 9f) }
        val left = contours.minOf { c -> xs(c).min() }
        val right = contours.maxOf { c -> xs(c).max() }
    }

    private const val RIBBON_POINTS = 96

    /** Icon coordinates (512 x 512) placed where the wordmark images draw the symbol. */
    private fun symbol(vararg points: Int) = FloatArray(points.size) { i ->
        points[i] * 224f / 512f + if (i % 2 == 0) 143f else 9f
    }

    private fun ellipse(cx: Float, cy: Float, rx: Float, ry: Float) = FloatArray(96) { i ->
        val angle = 2f * PI.toFloat() * (i / 2) / 48f
        if (i % 2 == 0) cx + rx * cos(angle) else cy + ry * sin(angle)
    }

    /** A comma around the symbol centre: thin at its start, thick at its end. */
    private fun taperedArc(centre: Float): FloatArray {
        val points = ArrayList<Float>()
        fun add(angle: Float, radius: Float) {
            val radians = angle * PI.toFloat() / 180f
            points += SYMBOL_X + radius * cos(radians)
            points += SYMBOL_Y + radius * sin(radians)
        }
        val steps = 24
        val radius = 74f
        fun half(t: Float) = 4.5f + 6f * t
        fun cap(end: Float, from: Float) {
            val angle = (centre - 36f + 72f * end) * PI.toFloat() / 180f
            for (i in 1..7) {
                val turn = angle + from + PI.toFloat() * i / 8f
                points += SYMBOL_X + radius * cos(angle) + half(end) * cos(turn)
                points += SYMBOL_Y + radius * sin(angle) + half(end) * sin(turn)
            }
        }
        for (i in 0..steps) add(centre - 36f + 72f * i / steps, radius + half(i / steps.toFloat()))
        cap(end = 1f, from = 0f)
        for (i in steps downTo 0) add(centre - 36f + 72f * i / steps, radius - half(i / steps.toFloat()))
        cap(end = 0f, from = PI.toFloat())
        return points.toFloatArray()
    }

    private fun xs(points: FloatArray) = List(points.size / 2) { points[it * 2] }

    private fun subdivide(points: FloatArray, step: Float): FloatArray {
        val result = ArrayList<Float>()
        forEachSide(points) { x0, y0, x1, y1 ->
            val parts = max(1, (hypot(x1 - x0, y1 - y0) / step).toInt())
            for (i in 0 until parts) {
                result += x0 + (x1 - x0) * i / parts
                result += y0 + (y1 - y0) * i / parts
            }
        }
        return result.toFloatArray()
    }

    private fun resample(points: FloatArray, count: Int): FloatArray {
        var length = 0f
        forEachSide(points) { x0, y0, x1, y1 -> length += hypot(x1 - x0, y1 - y0) }
        val spacing = length / count
        val result = FloatArray(count * 2)
        var travelled = 0f
        var next = 0
        forEachSide(points) { x0, y0, x1, y1 ->
            val side = hypot(x1 - x0, y1 - y0)
            while (next < count && next * spacing <= travelled + side) {
                val t = if (side == 0f) 0f else (next * spacing - travelled) / side
                result[next * 2] = x0 + (x1 - x0) * t
                result[next * 2 + 1] = y0 + (y1 - y0) * t
                next++
            }
            travelled += side
        }
        return result
    }

    /** Start the second outline where the points travel the least, so the shape never twists. */
    private fun alignTo(reference: FloatArray, points: FloatArray): FloatArray {
        val count = points.size / 2
        val shift = (0 until count).minByOrNull { offset ->
            var cost = 0.0
            for (i in 0 until count) {
                val j = (i + offset) % count
                val dx = reference[i * 2] - points[j * 2]
                val dy = reference[i * 2 + 1] - points[j * 2 + 1]
                cost += dx * dx + dy * dy
            }
            cost
        } ?: 0
        return FloatArray(points.size) { i -> points[(i + shift * 2) % points.size] }
    }

    private inline fun forEachSide(points: FloatArray, action: (Float, Float, Float, Float) -> Unit) {
        val count = points.size / 2
        for (i in 0 until count) {
            val j = (i + 1) % count
            action(points[i * 2], points[i * 2 + 1], points[j * 2], points[j * 2 + 1])
        }
    }
}
