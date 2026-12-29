package com.kovelyx.maintenance.ui

import kotlin.test.Test
import kotlin.test.assertEquals

class ProfileGridColumnsTest {
    private fun columns(items: Int, width: Float) = profileGridColumns(items, width, card = 150f, gap = 20f)

    @Test
    fun phoneKeepsTwoColumns() {
        assertEquals(listOf(1, 2, 2, 2), (1..4).map { columns(it, 328f) })
        assertEquals(2, columns(3, 288f))
    }

    @Test
    fun widerScreensFillTheRowsEvenly() {
        assertEquals(3, columns(3, 692f))
        assertEquals(3, columns(5, 692f))
        assertEquals(6, columns(6, 1200f))
    }
}
