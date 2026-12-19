package com.kovelyx.maintenance.ui

internal fun settingAliases(key: String): String = when (key) {
    "tmdb-more-like-this", "meta-more-like-this", "trakt-more-like-this-source" ->
        "films recommandés recommander suggestions similaires séries à voir aussi recommandations"
    "sync-status" -> "sync synchro syncro synchronisation synchroniser hors ligne cloud cloudflare historique de visionnage vus reprise progression bibliothèque synchronisation des catalogues et historiques ma collection extensions addons profils mes appareils sauvegarde diagnostic en attente clé tmdb verrouillage"
    "recent-searches" -> "historique historiques recherches récentes effacer supprimer"
    "account" -> "cloud cloudflare synchro synchronisation compte profils appareils"
    "tracking", "trakt-watch-progress" -> "historique progression reprise lecture vus bibliothèque"
    "continue-watching" -> "continuer regarder reprise lecture historique"
    "collections", "home-layout" -> "ma collection catalogues accueil ordre affiches"
    "addons" -> "extensions addons modules manifest json"
    "playback" -> "lecteur vidéo vlc exoplayer beta externe sous titres audio"
    "switch-profile" -> "profil profils code pin verrouillage"
    "tmdb-api-key" -> "clé clef api tmdb tdmb verrou verrouiller verrouillée verrouillage lock partage de la clé sur mes profils appareils ma collection"
    "check-updates" -> "mise à jour version"
    else -> ""
}

private val spaces = Regex(" +")
internal fun String.foldSettingText(): String = buildString {
    for (c in this@foldSettingText.lowercase()) when (c) {
        'é', 'è', 'ê', 'ë' -> append('e')
        'à', 'â', 'ä' -> append('a')
        'î', 'ï' -> append('i')
        'ô', 'ö' -> append('o')
        'ù', 'û', 'ü' -> append('u')
        'ç' -> append('c')
        'œ' -> append("oe")
        in '\u0300'..'\u036f' -> Unit
        else -> append(if (c.isLetterOrDigit()) c else ' ')
    }
}.trim().replace(spaces, " ")

internal fun allowProfileRecommendations(enabled: Boolean?, useMoreLikeThis: Boolean, pinned: Boolean) =
    useMoreLikeThis && (enabled ?: pinned)

internal fun <T> List<T>.relatedTitles(currentId: Int, type: String, id: (T) -> Int,
    mediaType: (T) -> String?, title: (T) -> String?): List<T> =
    filter { item ->
        id(item) > 0 && id(item) != currentId && !title(item).isNullOrBlank() &&
            (mediaType(item).isNullOrBlank() || mediaType(item).equals(type, ignoreCase = true))
    }.distinctBy(id)
