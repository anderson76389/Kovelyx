package com.kovelyx.app.core.ui

private const val HomeClassList = "performance/home-classes.txt"

/**
 * Reads the classes of the home screen from disk while the profile screen is shown. Java otherwise
 * loads them one by one at the moment the home screen opens, which freezes the window.
 *
 * The list was recorded from a real opening of the home screen (`-Xlog:class+load`). A name that no
 * longer exists is skipped, so an outdated list only makes the opening less fast.
 */
internal object DesktopHomeWarmup {
    fun start() {
        Thread({ loadClasses(classNames()) }, "kovelyx-home-warmup").apply {
            isDaemon = true
            priority = Thread.MIN_PRIORITY
            start()
        }
    }

    fun classNames(): List<String> =
        javaClass.classLoader.getResourceAsStream(HomeClassList)
            ?.bufferedReader()?.useLines { lines -> lines.filter(String::isNotBlank).toList() }
            .orEmpty()

    /** Loads without running any initializer, and returns how many classes were found. */
    fun loadClasses(names: List<String>): Int = names.count { name ->
        try {
            Class.forName(name, false, javaClass.classLoader)
            true
        } catch (_: ClassNotFoundException) {
            false
        } catch (_: LinkageError) {
            false
        }
    }
}
