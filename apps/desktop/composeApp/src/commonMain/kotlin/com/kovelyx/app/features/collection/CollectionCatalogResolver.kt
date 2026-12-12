package com.kovelyx.app.features.collection

import com.kovelyx.app.features.addons.AddonCatalog
import com.kovelyx.app.features.addons.ManagedAddon
import com.kovelyx.app.features.addons.enabledAddons

internal data class ResolvedCollectionCatalog(
    val addon: ManagedAddon,
    val catalog: AddonCatalog,
)

internal fun List<ManagedAddon>.findCollectionCatalog(
    source: CollectionCatalogSource,
): ResolvedCollectionCatalog? {
    val activeAddons = enabledAddons()
    val declaredAddon = activeAddons.firstOrNull { it.manifest?.id == source.addonId }
    val declaredCatalog = declaredAddon?.manifest?.catalogs?.findSourceCatalog(source)
    if (declaredAddon != null && declaredCatalog != null) {
        return ResolvedCollectionCatalog(addon = declaredAddon, catalog = declaredCatalog)
    }

    val exact = activeAddons.mapNotNull { addon ->
        val catalog = addon.manifest?.catalogs?.findSourceCatalog(source) ?: return@mapNotNull null
        ResolvedCollectionCatalog(addon = addon, catalog = catalog)
    }
    if (exact.isNotEmpty()) return exact.singleOrNull()
    // AIO Metadata prefixes change between configured instances. Only an
    // unambiguous semantic catalog ID may reconnect an imported collection.
    val semantic = source.catalogId.aioMetadataCatalogKey() ?: return null
    return activeAddons.flatMap { addon ->
        addon.manifest?.catalogs.orEmpty().filter {
            it.type == source.type && it.id.aioMetadataCatalogKey() == semantic
        }.map { ResolvedCollectionCatalog(addon, it) }
    }.singleOrNull()
}

internal fun List<AvailableCatalog>.findAvailableCatalog(
    source: CollectionCatalogSource,
): AvailableCatalog? {
    val declaredCatalogs = filter { it.addonId == source.addonId }
    declaredCatalogs.findSourceCatalog(source)?.let { return it }
    val exact = groupBy { it.addonId }.values.mapNotNull { it.findSourceCatalog(source) }
    if (exact.isNotEmpty()) return exact.singleOrNull()
    val semantic = source.catalogId.aioMetadataCatalogKey() ?: return null
    return filter { it.type == source.type && it.catalogId.aioMetadataCatalogKey() == semantic }.singleOrNull()
}

private val aioMetadataCatalogPattern =
    Regex("^aiometa-[A-Za-z0-9_-]+\\.(tmdb\\.(?:list\\.[0-9]+|discover\\.[A-Za-z0-9_-]+))$")

internal fun String.aioMetadataCatalogKey(): String? =
    aioMetadataCatalogPattern.matchEntire(substringBefore(","))?.groupValues?.get(1)

private fun List<AddonCatalog>.findSourceCatalog(source: CollectionCatalogSource): AddonCatalog? =
    find { it.id == source.catalogId && it.type == source.type }
        ?: find { it.id == source.catalogId.substringBefore(",") && it.type == source.type }

private fun List<AvailableCatalog>.findSourceCatalog(source: CollectionCatalogSource): AvailableCatalog? =
    find { it.catalogId == source.catalogId && it.type == source.type }
        ?: find { it.catalogId == source.catalogId.substringBefore(",") && it.type == source.type }

/** Only changes affecting this folder can restart its loads. A manifest arriving
 * after the collection snapshot is a meaningful change, unlike refresh flags. */
internal fun Collection?.folderLoadSignature(
    folderId: String,
    addons: List<ManagedAddon>,
): Pair<Collection?, List<Pair<String, AddonCatalog>?>> {
    val folder = this?.folders?.firstOrNull { it.id == folderId }
    val selected = if (folder == null) null else this?.copy(folders = listOf(folder))
    val routes = folder?.resolvedSources.orEmpty().map { source ->
        source.addonCatalogSource()?.let { addons.findCollectionCatalog(it) }
            ?.let { it.addon.manifestUrl to it.catalog }
    }
    return selected to routes
}
