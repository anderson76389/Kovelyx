package com.kovelyx.tv.ui.screens.home

internal fun rapidHeroMove(sameRow: Boolean, previousMs: Long, nowMs: Long): Boolean =
    sameRow && previousMs > 0L && nowMs - previousMs in 0L..300L

/** Only the initial version may be warmed. Revalidation always has its own entry. */
internal fun posterMemoryKey(url: String, width: Int, height: Int, version: Int = 0): String =
    "${url}_${width}x${height}_v$version"

// Lazy list indices are in data order even for right-to-left layouts.
internal fun adjacentPosterIndex(first: Int, last: Int, size: Int, backwards: Boolean): Int? {
    if (first < 0 || last < first || last >= size) return null
    return (if (backwards) first - 1 else last + 1).takeIf { it in 0 until size }
}
