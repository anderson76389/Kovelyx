package com.kovelyx.app.features.home

import com.kovelyx.app.core.i18n.localizedMediaTypeLabel
import com.kovelyx.app.features.addons.AddonCatalog
import com.kovelyx.app.features.addons.AddonManifest
import com.kovelyx.app.features.addons.ManagedAddon
import com.kovelyx.app.features.addons.enabledAddons
import com.kovelyx.app.features.catalog.supportsPagination
import com.kovelyx.app.features.servers.ServerCatalog
import kotlinx.coroutines.runBlocking
import nuvio.composeapp.generated.resources.Res
import nuvio.composeapp.generated.resources.home_catalog_default_title
import org.jetbrains.compose.resources.getString

data class HomeCatalogDefinition(
    val key: String,
    val defaultTitle: String,
    val catalogName: String,
    val addonName: String,
    val manifestUrl: String,
    val type: String,
    val catalogId: String,
    val supportsPagination: Boolean,
    val descriptorSignature: String,
    val serverConnectionId: String? = null,
) {
    val cacheKey: String
        get() = "$key|$descriptorSignature"

    fun titleFor(showCatalogType: Boolean, french: Boolean = isFrenchCatalogLanguage()): String {
        if (french) frenchGenericCatalogName(catalogName, type)?.let { return it }
        return if (showCatalogType) defaultTitle else catalogName
    }
}

internal fun isFrenchCatalogLanguage(): Boolean {
    val language = com.kovelyx.app.features.tmdb.TmdbSettingsRepository.snapshot().language
    return if (language.isBlank()) localizedMediaTypeLabel("movie").startsWith("film", ignoreCase = true)
    else language.substringBefore('-').equals("fr", ignoreCase = true)
}

internal fun frenchGenericCatalogName(name: String, type: String): String? {
    val movie = type.equals("movie", ignoreCase = true)
    val series = type.equals("series", ignoreCase = true) || type.equals("tv", ignoreCase = true)
    return when (name.trim().lowercase()) {
        "new movies", "latest movies" -> "Nouveaux films"
        "new anime", "latest anime" -> "Nouveaux animés"
        "popular anime" -> "Animés populaires"
        "trending anime" -> "Animés tendance"
        "top rated anime" -> "Animés les mieux notés"
        "top 25 movies" -> "Top 25 films"
        "top 25 series", "top 25 tv shows" -> "Top 25 séries"
        "top 25 anime" -> "Top 25 animés"
        "coming soon movies", "upcoming movies" -> "Films à venir"
        "coming soon series", "upcoming series", "coming soon tv shows" -> "Séries à venir"
        "coming soon anime", "upcoming anime" -> "Animés à venir"
        "watchlist" -> "Liste à regarder"
        "movie watchlist", "movies watchlist" -> "Films à regarder"
        "series watchlist", "tv show watchlist" -> "Séries à regarder"
        "recommended movies" -> "Films recommandés"
        "recommended series", "recommended tv shows" -> "Séries recommandées"
        "recommended", "recommendations" -> "Recommandations"
        "up next", "next up" -> "À suivre"
        "unwatched" -> "Non visionnés"
        "calendar" -> "Calendrier"
        "all" -> "Tout"
        "movies" -> "Films"
        "series", "tv shows" -> "Séries"
        "anime" -> "Animés"
        "new this season" -> "Nouveautés de la saison"
        "top all time movies" -> "Films les mieux notés de tous les temps"
        "top all time series" -> "Séries les mieux notées de tous les temps"
        "for you" -> "Pour vous"
        "recently added" -> "Ajouts récents"
        "discover" -> "Découvrir"
        "new series", "latest series", "new tv shows" -> "Nouvelles séries"
        "popular movies" -> "Films populaires"
        "popular series", "popular tv shows" -> "Séries populaires"
        "trending movies" -> "Films tendance"
        "trending series", "trending tv shows" -> "Séries tendance"
        "top rated movies" -> "Films les mieux notés"
        "top rated series", "top rated tv shows" -> "Séries les mieux notées"
        "new", "latest", "new releases" -> when { movie -> "Nouveaux films"; series -> "Nouvelles séries"; else -> null }
        "popular" -> when { movie -> "Films populaires"; series -> "Séries populaires"; else -> null }
        "trending" -> when { movie -> "Films tendance"; series -> "Séries tendance"; else -> null }
        "top rated" -> when { movie -> "Films les mieux notés"; series -> "Séries les mieux notées"; else -> null }
        else -> null
    }
}

fun buildAddonCatalogRefreshSignature(addons: List<ManagedAddon>): List<String> =
    addons.enabledAddons().map { addon ->
        val signature = CatalogDescriptorSignature()
        signature.addAddon(addon)
        addon.manifest?.let { manifest ->
            signature.addManifest(manifest)
            manifest.catalogs.forEach(signature::addCatalog)
        }
        signature.value()
    }.sorted()

fun buildHomeCatalogDefinitions(addons: List<ManagedAddon>): List<HomeCatalogDefinition> =
    addons.enabledAddons().mapNotNull { addon ->
        val manifest = addon.manifest ?: return@mapNotNull null
        addon to manifest
    }.flatMap { (addon, manifest) ->
        manifest.catalogs
            .filter { catalog -> catalog.extra.none { it.isRequired } }
            .map { catalog ->
                HomeCatalogDefinition(
                    key = "${manifest.id}:${catalog.type}:${catalog.id}",
                    defaultTitle = runBlocking {
                        getString(
                            Res.string.home_catalog_default_title,
                            catalog.name,
                            localizedMediaTypeLabel(catalog.type),
                        )
                    },
                    catalogName = catalog.name,
                    addonName = addon.displayTitle,
                    manifestUrl = addon.manifestUrl,
                    type = catalog.type,
                    catalogId = catalog.id,
                    supportsPagination = catalog.supportsPagination(),
                    descriptorSignature = buildHomeCatalogDescriptorSignature(addon, manifest, catalog),
                )
            }
    }.distinctBy(HomeCatalogDefinition::key) + ServerCatalog.homeDefinitions()

private fun buildHomeCatalogDescriptorSignature(
    addon: ManagedAddon,
    manifest: AddonManifest,
    catalog: AddonCatalog,
): String {
    val signature = CatalogDescriptorSignature()
    signature.addAddon(addon)
    signature.addManifest(manifest)
    signature.addCatalog(catalog)
    return signature.value()
}

private class CatalogDescriptorSignature {
    private var hash = -3750763034362895579L

    fun add(value: String?) {
        val text = value.orEmpty()
        mix(text.length)
        text.forEach { character -> mix(character.code) }
    }

    fun add(value: Boolean) {
        mix(if (value) 1 else 0)
    }

    fun add(value: Int?) {
        mix(value ?: Int.MIN_VALUE)
    }

    fun addAddon(addon: ManagedAddon) {
        add(addon.userSetName)
        add(addon.enabled)
        add(addon.isRefreshing)
        add(addon.errorMessage)
        add(addon.manifestUrl)
    }

    fun addManifest(manifest: AddonManifest) {
        add(manifest.id)
        add(manifest.name)
        add(manifest.version)
        add(manifest.description)
        add(manifest.logoUrl)
        add(manifest.transportUrl)
        manifest.types.forEach(::add)
        manifest.idPrefixes.forEach(::add)
        manifest.resources.forEach { resource ->
            add(resource.name)
            resource.types.forEach(::add)
            resource.idPrefixes.forEach(::add)
        }
        add(manifest.behaviorHints.configurable)
        add(manifest.behaviorHints.configurationRequired)
        add(manifest.behaviorHints.adult)
        add(manifest.behaviorHints.p2p)
    }

    fun addCatalog(catalog: AddonCatalog) {
        add(catalog.type)
        add(catalog.id)
        add(catalog.name)
        add(catalog.supportsPagination())
        catalog.extra.forEach { extra ->
            add(extra.name)
            add(extra.isRequired)
            extra.options.forEach(::add)
            add(extra.optionsLimit)
        }
    }

    fun value(): String = hash.toULong().toString(16)

    private fun mix(value: Int) {
        hash = (hash xor value.toLong()) * 1099511628211L
    }
}

internal fun String.displayLabel(): String = localizedMediaTypeLabel(this)
