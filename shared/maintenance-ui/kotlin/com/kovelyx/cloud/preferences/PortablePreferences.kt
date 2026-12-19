package com.kovelyx.cloud.preferences

import kotlinx.serialization.json.*

/** Only portable choices. Device decoders, local paths, private URLs and tokens stay on the device. */
internal object PortablePreferences {
    const val METADATA = "metadata_modules_v1"
    const val PLAYER = "player_choices_v1"
    const val SOURCE = "recommendation_source_v1"
    val stores = mapOf(METADATA to "tmdb_settings", PLAYER to "player_settings", SOURCE to "trakt_settings")
    val metadata = setOf(
        "tmdb_enabled",
        "tmdb_use_trailers",
        "tmdb_use_artwork",
        "tmdb_use_basic_info",
        "tmdb_use_details",
        "tmdb_use_credits",
        "tmdb_use_productions",
        "tmdb_use_networks",
        "tmdb_use_episodes",
        "tmdb_use_more_like_this",
        "tmdb_use_collections"
    )
    val flags = setOf(
        "skip_intro_enabled",
        "subtitle_outline_enabled",
        "subtitle_bold",
        "subtitle_strip_sdh",
        "subtitle_use_forced_subtitles",
        "subtitle_show_only_preferred_languages",
        "stream_auto_play_next_episode_enabled",
        "stream_auto_play_next_episode_fallback_enabled",
        "stream_auto_play_reuse_binge_group"
    )
    val languages = setOf(
        "preferred_audio_language",
        "secondary_preferred_audio_language",
        "subtitle_preferred_language",
        "subtitle_secondary_language"
    )
    val optional = setOf("secondary_preferred_audio_language", "subtitle_secondary_language")
    private val code = Regex("[A-Za-z0-9_-]{1,35}")

    fun validate(feature: String, data: JsonObject) {
        for ((key, element) in data) {
            val value = element.jsonPrimitive
            require(when (feature) {
                METADATA -> key in metadata && !value.isString && value.booleanOrNull != null
                PLAYER -> when (key) {
                    in languages -> value.isString && (code.matches(value.content) || key in optional && value.content.isEmpty())
                    in flags -> !value.isString && value.booleanOrNull != null
                    else -> false
                }
                SOURCE -> key == "more_like_this_source" && value.isString && value.content in setOf("TMDB", "TRAKT")
                else -> false
            }) { "Réglage de profil incompatible" }
        }
    }

    /** Merge independent edits against the last acknowledged values, including explicit false. */
    fun merge(feature: String, baseline: JsonObject?, local: JsonObject, remote: JsonObject?,
              firstEdit: Boolean): JsonObject {
        validate(feature, local)
        if (remote != null) validate(feature, remote)
        val result = remote.orEmpty().toMutableMap()
        for ((key, value) in local) {
            val edited = if (baseline == null) firstEdit else baseline[key] != value
            if (edited || key !in result) result[key] = value
        }
        return JsonObject(result)
    }
}
