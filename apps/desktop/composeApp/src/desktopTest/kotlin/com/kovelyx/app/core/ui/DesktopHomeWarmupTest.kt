package com.kovelyx.app.core.ui

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class DesktopHomeWarmupTest {
    @Test fun `the recorded home classes are still those of the app`() {
        val names = DesktopHomeWarmup.classNames()
        assertTrue(names.size > 1_000)
        assertTrue(DesktopHomeWarmup.loadClasses(names) > names.size / 2)
    }

    @Test fun `a class that no longer exists is skipped`() {
        assertEquals(1, DesktopHomeWarmup.loadClasses(listOf("com.kovelyx.app.Removed", "java.lang.String")))
    }
}
