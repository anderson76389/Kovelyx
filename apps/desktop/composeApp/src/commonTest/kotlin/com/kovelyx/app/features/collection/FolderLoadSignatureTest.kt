package com.kovelyx.app.features.collection

import com.kovelyx.app.features.addons.AddonCatalog
import com.kovelyx.app.features.addons.AddonManifest
import com.kovelyx.app.features.addons.ManagedAddon
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertNull

class FolderLoadSignatureTest {
    private val source = CollectionSource(addonId = "example", type = "movie", catalogId = "films")
    private val folder = CollectionFolder(id = "f", title = "Films", sources = listOf(source))
    private val collection = Collection(id = "c", title = "Collection", folders = listOf(folder))
    private val url = "https://example.invalid/manifest.json"
    private val catalog = AddonCatalog("movie", "films", "Films")
    private val manifest = AddonManifest(id = "example", name = "Test", description = "",
        version = "1", resources = emptyList(), types = listOf("movie"),
        catalogs = listOf(catalog), transportUrl = url)

    @Test fun delayedManifestTriggersReloadButRefreshFlagsDoNot() {
        val missing = collection.folderLoadSignature("f", emptyList())
        val pending = ManagedAddon(url, isRefreshing = true)
        val ready = pending.copy(manifest = manifest, isRefreshing = false)
        assertEquals(missing, collection.folderLoadSignature("f", listOf(pending)))
        val loaded = collection.folderLoadSignature("f", listOf(ready))
        assertNotEquals(missing, loaded)
        assertEquals(url to catalog, loaded.second.single())
        assertEquals(loaded, collection.folderLoadSignature("f", listOf(ready.copy(isRefreshing = true))))
        assertEquals(missing, collection.folderLoadSignature("f", listOf(ready.copy(enabled = false))))
    }

    @Test fun delayedCollectionAndChangedSourceTriggerReload() {
        val absent: Collection? = null
        assertNull(absent.folderLoadSignature("f", emptyList()).first)
        val loaded = collection.folderLoadSignature("f", emptyList())
        assertNotEquals(absent.folderLoadSignature("f", emptyList()), loaded)
        val updated = collection.copy(folders = listOf(folder.copy(sources = listOf(source.copy(catalogId = "other")))))
        assertNotEquals(loaded, updated.folderLoadSignature("f", emptyList()))
        assertEquals(loaded, collection.copy(folders = collection.folders + CollectionFolder("unrelated", "Other"))
            .folderLoadSignature("f", emptyList()))
    }
}
