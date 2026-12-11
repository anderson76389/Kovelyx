package com.kovelyx.app.features.collection

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class CollectionCatalogKeyTest {
    @Test
    fun importedCatalogWithSuffixMatchesTheInstalledInstance() {
        val installed = "aiometa-new.tmdb.list.42".aioMetadataCatalogKey()
        assertEquals("tmdb.list.42", installed)
        assertEquals(installed, "aiometa-old.tmdb.list.42,genre".aioMetadataCatalogKey())
        assertNull("other.tmdb.list.42,genre".aioMetadataCatalogKey())
    }
}
