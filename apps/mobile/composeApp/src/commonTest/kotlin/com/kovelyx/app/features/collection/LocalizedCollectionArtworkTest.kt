package com.kovelyx.app.features.collection

import kotlinx.serialization.json.Json
import kotlin.test.Test
import kotlin.test.assertTrue
import kotlin.test.assertFalse

class LocalizedCollectionArtworkTest {
    @Test
    fun onlyExplicitStockFallbackRendersFrenchOverlay() {
        val json = """{"id":"folder-fr","title":"Aventure","coverImageUrl":"https://example.test/background","heroBackdropUrl":"https://example.test/background","focusGifEnabled":false,"localizedArtwork":true}"""
        val folder = Json.decodeFromString<CollectionFolder>(json)
        assertTrue(folder.showLocalizedArtwork)
        assertFalse(folder.copy(localizedArtwork = false).showLocalizedArtwork)
        assertFalse(folder.copy(focusGifEnabled = true).showLocalizedArtwork)
        assertFalse(folder.copy(coverImageUrl = "https://example.test/custom").showLocalizedArtwork)
        assertFalse(folder.copy(titleLogoUrl = "https://example.test/custom-logo").showLocalizedArtwork)
        assertTrue(Json.decodeFromString<CollectionFolder>(Json.encodeToString(CollectionFolder.serializer(), folder)).showLocalizedArtwork)
    }
}
