package com.kovelyx.app.core.ui

private const val LowPowerMaxHeapBytes = 2_304L * 1024 * 1024
private const val LowPowerMaxProcessors = 4

/**
 * Modest PCs: about 8 GB of RAM or less, or at most four hardware threads.
 *
 * The JVM's default maximum heap is a quarter of physical memory and Kovelyx does not
 * override it, so it identifies an 8 GB machine without a native call.
 */
internal fun isLowPowerPc(maxHeapBytes: Long, processors: Int): Boolean =
    maxHeapBytes <= LowPowerMaxHeapBytes || processors <= LowPowerMaxProcessors

internal object DesktopPerformance {
    val lowPower: Boolean by lazy {
        val runtime = Runtime.getRuntime()
        isLowPowerPc(runtime.maxMemory(), runtime.availableProcessors())
    }

    /** Posters are drawn a few hundred pixels wide; decoding them at 1536 px only costs memory. */
    val imageSourceSizePx: Int get() = if (lowPower) 768 else 1536
}

private val originalTmdbBackdrop = Regex("""^https://image\.tmdb\.org/t/p/original/([^?#]+\.jpg)$""", RegexOption.IGNORE_CASE)

/**
 * An original backdrop is often 3840 px wide: about 32 MiB once decoded, for each slide of
 * the home banner. Modest PCs use TMDB's 1280 px version; logos (PNG/SVG) are left alone.
 */
internal fun lowPowerBackdropUrl(url: String): String =
    originalTmdbBackdrop.replace(url) { "https://image.tmdb.org/t/p/w1280/${it.groupValues[1]}" }
