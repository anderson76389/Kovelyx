package com.kovelyx.tv.ui.screens.collection

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CatalogueAccessRetryTest {
    @Test
    fun `retry empty source after a newer access revision`() {
        assertTrue(shouldRetryCatalogueAccess(0, 1, true, false, false))
    }

    @Test
    fun `same revision never causes repeated requests`() {
        assertFalse(shouldRetryCatalogueAccess(1, 1, true, false, false))
        assertFalse(shouldRetryCatalogueAccess(2, 1, true, false, false))
    }

    @Test
    fun `no credentials and no initial attempt do not retry`() {
        assertFalse(shouldRetryCatalogueAccess(0, 1, false, false, false))
        assertFalse(shouldRetryCatalogueAccess(null, 1, true, false, false))
    }

    @Test
    fun `loaded and loading sources are preserved`() {
        assertFalse(shouldRetryCatalogueAccess(0, 1, true, true, false))
        assertFalse(shouldRetryCatalogueAccess(0, 1, true, false, true))
    }
}
