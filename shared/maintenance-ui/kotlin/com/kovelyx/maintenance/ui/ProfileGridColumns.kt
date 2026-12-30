package com.kovelyx.maintenance.ui

/** Columns for evenly filled rows: 3 profiles share one row when they fit, 5 become 3 + 2. */
internal fun profileGridColumns(items: Int, width: Float, card: Float, gap: Float): Int {
    if (items <= 1) return 1
    val fitting = ((width + gap) / (card + gap)).toInt().coerceAtLeast(2)
    val rows = (items + fitting - 1) / fitting
    return (items + rows - 1) / rows
}
