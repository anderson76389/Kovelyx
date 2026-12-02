package com.kovelyx.tv.ui.components

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp

/** TV-readable watch state: hollow ring before viewing; solid circle with a cut-out tick once viewed. */
internal fun watchedActionIcon(watched: Boolean): ImageVector = if (watched) watchedFilled else watchedOutline

private val watchedOutline = ImageVector.Builder(
    name = "WatchStateOutline", defaultWidth = 24.dp, defaultHeight = 24.dp,
    viewportWidth = 24f, viewportHeight = 24f,
).apply {
    path(stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f) {
        moveTo(12f, 2.5f)
        curveTo(17.25f, 2.5f, 21.5f, 6.75f, 21.5f, 12f)
        curveTo(21.5f, 17.25f, 17.25f, 21.5f, 12f, 21.5f)
        curveTo(6.75f, 21.5f, 2.5f, 17.25f, 2.5f, 12f)
        curveTo(2.5f, 6.75f, 6.75f, 2.5f, 12f, 2.5f)
        close()
    }
    path(stroke = SolidColor(Color.Black), strokeLineWidth = 2.4f,
        strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round) {
        moveTo(7.5f, 12f); lineTo(10.5f, 15f); lineTo(16.8f, 8.7f)
    }
}.build()

private val watchedFilled = ImageVector.Builder(
    name = "WatchStateFilled", defaultWidth = 24.dp, defaultHeight = 24.dp,
    viewportWidth = 24f, viewportHeight = 24f,
).apply {
    path(fill = SolidColor(Color.Black), pathFillType = PathFillType.EvenOdd) {
        moveTo(12f, 1.5f)
        curveTo(17.8f, 1.5f, 22.5f, 6.2f, 22.5f, 12f)
        curveTo(22.5f, 17.8f, 17.8f, 22.5f, 12f, 22.5f)
        curveTo(6.2f, 22.5f, 1.5f, 17.8f, 1.5f, 12f)
        curveTo(1.5f, 6.2f, 6.2f, 1.5f, 12f, 1.5f)
        close()
        moveTo(6.55f, 12.9f)
        quadTo(5.65f, 12f, 6.55f, 11.1f)
        quadTo(7.45f, 10.2f, 8.35f, 11.1f)
        lineTo(10.5f, 13.25f)
        lineTo(15.85f, 7.9f)
        quadTo(16.75f, 7f, 17.65f, 7.9f)
        quadTo(18.55f, 8.8f, 17.65f, 9.7f)
        lineTo(11.4f, 15.95f)
        quadTo(10.5f, 16.85f, 9.6f, 15.95f)
        close()
    }
}.build()
