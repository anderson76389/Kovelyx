package com.kovelyx.tv.ui.screens.home

internal fun rapidHeroMove(sameRow: Boolean, previousMs: Long, nowMs: Long): Boolean =
    sameRow && previousMs > 0L && nowMs - previousMs in 0L..300L

/** Only the initial version may be warmed. Revalidation always has its own entry. */
internal fun posterMemoryKey(url: String, width: Int, height: Int, version: Int = 0): String =
    "${url}_${width}x${height}_v$version"
