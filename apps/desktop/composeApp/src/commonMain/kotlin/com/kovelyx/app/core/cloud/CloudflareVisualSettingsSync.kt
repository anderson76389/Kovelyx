package com.kovelyx.app.core.cloud

import com.kovelyx.cloud.catalogues.CatalogueStateStore
import com.kovelyx.cloud.preferences.*
import com.kovelyx.app.core.auth.AuthRepository
import com.kovelyx.app.core.auth.AuthState
import com.kovelyx.app.core.sync.SyncClientIdentityStorage
import com.kovelyx.app.core.ui.*
import com.kovelyx.app.core.poster.CustomPosterUrlRepository
import com.kovelyx.app.core.poster.CustomPosterUrlStorage
import com.kovelyx.app.features.collection.CollectionMobileSettingsRepository
import com.kovelyx.app.features.collection.CollectionMobileSettingsStorage
import com.kovelyx.app.features.details.MetaScreenSettingsRepository
import com.kovelyx.app.features.details.MetaScreenSettingsStorage
import com.kovelyx.app.features.profiles.ProfileRepository
import com.kovelyx.app.features.tmdb.TmdbSettingsRepository
import com.kovelyx.app.features.tmdb.TmdbSettingsStorage
import com.kovelyx.app.features.player.PlayerSettingsRepository
import com.kovelyx.app.features.player.PlayerSettingsStorage
import com.kovelyx.app.features.tracking.TrackingSettingsRepository
import com.kovelyx.app.features.trakt.MoreLikeThisSourcePreference
import com.kovelyx.app.features.settings.ThemeSettingsRepository
import com.kovelyx.app.features.settings.ThemeSettingsStorage
import com.kovelyx.app.features.home.HomeRepository
import com.kovelyx.app.features.streams.StreamBadgeSettingsStorage
import com.kovelyx.app.features.streams.StreamBadgeSettingsRepository
import com.kovelyx.app.features.watchprogress.ContinueWatchingPreferencesStorage
import com.kovelyx.app.features.watchprogress.ContinueWatchingPreferencesRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

/** Portable preferences only: never sends player hardware options or service credentials. */
object CloudflareVisualSettingsSync {
    internal val engine = PreferenceSnapshotEngine(object : CatalogueStateStore {
        override fun load(key: String) = SyncClientIdentityStorage.loadCloudflareCatalogues(key)
        override fun compareAndSave(key: String, expected: String?, next: String) =
            SyncClientIdentityStorage.compareAndSaveCloudflareCatalogues(key, expected, next)
    })
    @kotlin.concurrent.Volatile private var applying = false
    private fun uuid(profileId: Int) = ProfileRepository.state.value.profiles.firstOrNull { it.profileIndex == profileId }?.id
    private fun ensureLoaded() {
        ThemeSettingsRepository.ensureLoaded(); MetaScreenSettingsRepository.ensureLoaded()
        PosterCardStyleRepository.ensureLoaded(); CardDepthStyleRepository.ensureLoaded()
        CustomPosterUrlRepository.ensureLoaded(); CollectionMobileSettingsRepository.ensureLoaded()
        TrackingSettingsRepository.ensureLoaded()
    }

    private val features = listOf(
        PortablePreferences.SOURCE,
        PortablePreferences.METADATA,
        PortablePreferences.PLAYER,
        "visual_theme_v1",
        "visual_stream_badges_v1",
        "visual_continue_watching_v1",
        "visual_meta_v1",
        "visual_posters_v1",
        "visual_depth_v1",
        "visual_collection_v1",
        "metadata_language_v1",
        "visual_custom_poster_v1"
    )
    private fun snapshot(): Map<String, JsonObject> {
        ensureLoaded()
        return features.associateWith(::readFeature)
    }
    private fun readFeature(feature: String): JsonObject {
        fun text(value: String?) = buildJsonObject { put("value", value.orEmpty()) }
        return when (feature) {
            PortablePreferences.SOURCE -> buildJsonObject {
                put("more_like_this_source", TrackingSettingsRepository.uiState.value.moreLikeThisSource.name)
            }
            PortablePreferences.METADATA -> buildJsonObject {
                TmdbSettingsStorage.loadEnabled()?.let { put("tmdb_enabled", it) }
                TmdbSettingsStorage.loadUseTrailers()?.let { put("tmdb_use_trailers", it) }
                TmdbSettingsStorage.loadUseArtwork()?.let { put("tmdb_use_artwork", it) }
                TmdbSettingsStorage.loadUseBasicInfo()?.let { put("tmdb_use_basic_info", it) }
                TmdbSettingsStorage.loadUseDetails()?.let { put("tmdb_use_details", it) }
                TmdbSettingsStorage.loadUseCredits()?.let { put("tmdb_use_credits", it) }
                TmdbSettingsStorage.loadUseProductions()?.let { put("tmdb_use_productions", it) }
                TmdbSettingsStorage.loadUseNetworks()?.let { put("tmdb_use_networks", it) }
                TmdbSettingsStorage.loadUseEpisodes()?.let { put("tmdb_use_episodes", it) }
                TmdbSettingsStorage.loadUseMoreLikeThis()?.let { put("tmdb_use_more_like_this", it) }
                TmdbSettingsStorage.loadUseCollections()?.let { put("tmdb_use_collections", it) }
            }
            PortablePreferences.PLAYER -> buildJsonObject {
                PlayerSettingsStorage.loadPreferredAudioLanguage()?.let { put("preferred_audio_language", it) }
                put("secondary_preferred_audio_language", PlayerSettingsStorage.loadSecondaryPreferredAudioLanguage().orEmpty())
                PlayerSettingsStorage.loadPreferredSubtitleLanguage()?.let { put("subtitle_preferred_language", it) }
                put("subtitle_secondary_language", PlayerSettingsStorage.loadSecondaryPreferredSubtitleLanguage().orEmpty())
                PlayerSettingsStorage.loadSkipIntroEnabled()?.let { put("skip_intro_enabled", it) }
                PlayerSettingsStorage.loadSubtitleOutlineEnabled()?.let { put("subtitle_outline_enabled", it) }
                PlayerSettingsStorage.loadSubtitleBold()?.let { put("subtitle_bold", it) }
                PlayerSettingsStorage.loadSubtitleStripSdh()?.let { put("subtitle_strip_sdh", it) }
                PlayerSettingsStorage.loadSubtitleUseForcedSubtitles()?.let { put("subtitle_use_forced_subtitles", it) }
                PlayerSettingsStorage.loadSubtitleShowOnlyPreferredLanguages()?.let { put("subtitle_show_only_preferred_languages", it) }
                PlayerSettingsStorage.loadStreamAutoPlayNextEpisodeEnabled()?.let { put("stream_auto_play_next_episode_enabled", it) }
                PlayerSettingsStorage.loadStreamAutoPlayNextEpisodeFallbackEnabled()?.let { put("stream_auto_play_next_episode_fallback_enabled", it) }
                PlayerSettingsStorage.loadStreamAutoPlayReuseBingeGroup()?.let { put("stream_auto_play_reuse_binge_group", it) }
            }
            "visual_theme_v1" -> ThemeSettingsStorage.exportToSyncPayload()
            "visual_stream_badges_v1" -> StreamBadgeSettingsStorage.exportToSyncPayload()
            "visual_continue_watching_v1" -> text(ContinueWatchingPreferencesStorage.loadPayload())
            "visual_meta_v1" -> text(MetaScreenSettingsStorage.loadPayload())
            "visual_posters_v1" -> text(PosterCardStyleStorage.loadPayload())
            "visual_depth_v1" -> text(CardDepthStyleStorage.loadPayload())
            "visual_collection_v1" -> text(CollectionMobileSettingsStorage.loadPayload())
            "metadata_language_v1" -> buildJsonObject {
                put("language", TmdbSettingsRepository.snapshot().language)
            }
            "visual_custom_poster_v1" -> buildJsonObject {
                put("pattern", CustomPosterUrlStorage.loadPattern().orEmpty())
                put("screens", JsonArray(CustomPosterUrlStorage.loadEnabledScreens().orEmpty().sorted().map(::JsonPrimitive)))
                put("allScreens", CustomPosterUrlStorage.loadEnabledScreens() == null)
            }
            else -> error("Réglage de profil inconnu")
        }
    }

    fun edited() {
        if (!CloudflareAccountClient.enabled || applying) return
        val account = AuthRepository.state.value as? AuthState.Authenticated ?: return
        if (account.isAnonymous) return
        val profileId = ProfileRepository.activeProfileId
        val id = uuid(profileId) ?: return
        // The engine detects changed features against their durable baseline.
        // A first edit before initial sync must also win over an older remote value.
        val current = snapshot()
        val identity = account.userId to id
        val before = observed?.takeIf { it.first == identity }?.second
        observed = identity to current
        if (before == null || before == current) return
        current.filter { before[it.key] != it.value }.keys.forEach { engine.edited(account.userId, id, it) }
        CloudflareDataSync.request(profileId)
    }
    private var observed: Pair<Pair<String, String>, Map<String, JsonObject>>? = null
    fun observeBaseline() {
        val account = AuthRepository.state.value as? AuthState.Authenticated
        val id = uuid(ProfileRepository.activeProfileId)
        observed = if (account != null && id != null) (account.userId to id) to snapshot() else null
    }

    suspend fun synchronize(profileId: Int, id: String, rows: List<JsonObject>): Boolean {
        val owner = (AuthRepository.state.value as? AuthState.Authenticated)?.userId ?: return true
        fun current() = ProfileRepository.activeProfileId == profileId && uuid(profileId) == id &&
            CloudflareAccountClient.currentSession?.userId == owner &&
            (AuthRepository.state.value as? AuthState.Authenticated)?.userId == owner
        var ready = true
        withContext(Dispatchers.Main.immediate) { check(current()); ensureLoaded() }
        for (feature in features) {
            val ok = try {
                engine.synchronize(owner, id, feature, preferenceRow(rows, feature),
                    current = { withContext(Dispatchers.Main.immediate) { check(current()); readFeature(feature) } },
                    apply = { expected, next -> withContext(Dispatchers.Main.immediate) {
                        check(current())
                        if (readFeature(feature) != expected) false else {
                            applying = true
                            try {
                                apply(feature, next)
                                val identity = owner to id
                                observed?.takeIf { it.first == identity }?.let { (_, previous) ->
                                    observed = identity to (previous + (feature to readFeature(feature)))
                                }
                            } finally { applying = false }
                            true
                        }
                    } },
                    publish = { value, revision -> check(current()); CloudflareAccountClient.writeSync(id, "profile_settings", feature, value, revision) },
                    isCurrent = ::current)
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                check(current())
                false
            }
            if (!ok) ready = false
        }
        return ready
    }
    private fun apply(feature: String, value: JsonObject) {
        val text = value["value"]?.jsonPrimitive?.content.orEmpty()
        when (feature) {
            PortablePreferences.SOURCE -> TrackingSettingsRepository.setMoreLikeThisSource(
                MoreLikeThisSourcePreference.fromStorage(value["more_like_this_source"]?.jsonPrimitive?.content))
            PortablePreferences.METADATA -> {
                value["tmdb_enabled"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveEnabled)
                value["tmdb_use_trailers"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseTrailers)
                value["tmdb_use_artwork"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseArtwork)
                value["tmdb_use_basic_info"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseBasicInfo)
                value["tmdb_use_details"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseDetails)
                value["tmdb_use_credits"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseCredits)
                value["tmdb_use_productions"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseProductions)
                value["tmdb_use_networks"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseNetworks)
                value["tmdb_use_episodes"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseEpisodes)
                value["tmdb_use_more_like_this"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseMoreLikeThis)
                value["tmdb_use_collections"]?.jsonPrimitive?.boolean?.let(TmdbSettingsStorage::saveUseCollections)
                TmdbSettingsRepository.onProfileChanged()
            }
            PortablePreferences.PLAYER -> {
                value["preferred_audio_language"]?.jsonPrimitive?.content?.let { PlayerSettingsStorage.savePreferredAudioLanguage(it) }
                value["secondary_preferred_audio_language"]?.jsonPrimitive?.content?.let { PlayerSettingsStorage.saveSecondaryPreferredAudioLanguage(it.takeIf(String::isNotBlank)) }
                value["subtitle_preferred_language"]?.jsonPrimitive?.content?.let { PlayerSettingsStorage.savePreferredSubtitleLanguage(it) }
                value["subtitle_secondary_language"]?.jsonPrimitive?.content?.let { PlayerSettingsStorage.saveSecondaryPreferredSubtitleLanguage(it.takeIf(String::isNotBlank)) }
                value["skip_intro_enabled"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveSkipIntroEnabled)
                value["subtitle_outline_enabled"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveSubtitleOutlineEnabled)
                value["subtitle_bold"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveSubtitleBold)
                value["subtitle_strip_sdh"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveSubtitleStripSdh)
                value["subtitle_use_forced_subtitles"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveSubtitleUseForcedSubtitles)
                value["subtitle_show_only_preferred_languages"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveSubtitleShowOnlyPreferredLanguages)
                value["stream_auto_play_next_episode_enabled"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveStreamAutoPlayNextEpisodeEnabled)
                value["stream_auto_play_next_episode_fallback_enabled"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveStreamAutoPlayNextEpisodeFallbackEnabled)
                value["stream_auto_play_reuse_binge_group"]?.jsonPrimitive?.boolean?.let(PlayerSettingsStorage::saveStreamAutoPlayReuseBingeGroup)
                PlayerSettingsRepository.onProfileChanged()
            }
            "visual_stream_badges_v1" -> {
                StreamBadgeSettingsStorage.replaceFromSyncPayload(value)
                StreamBadgeSettingsRepository.onProfileChanged()
            }
            "visual_continue_watching_v1" -> {
                if (text.isNotBlank()) Json.parseToJsonElement(text).jsonObject
                ContinueWatchingPreferencesStorage.savePayload(text)
                ContinueWatchingPreferencesRepository.onProfileChanged()
            }
            "visual_theme_v1" -> { ThemeSettingsStorage.replaceFromSyncPayload(value); ThemeSettingsRepository.onProfileChanged() }
            "visual_meta_v1" -> { if (text.isNotBlank()) Json.parseToJsonElement(text).jsonObject
                MetaScreenSettingsStorage.savePayload(text); MetaScreenSettingsRepository.onProfileChanged() }
            "visual_posters_v1" -> { PosterCardStyleStorage.savePayload(text); PosterCardStyleRepository.onProfileChanged() }
            "visual_depth_v1" -> { CardDepthStyleStorage.savePayload(text); CardDepthStyleRepository.onProfileChanged() }
            "visual_collection_v1" -> { CollectionMobileSettingsStorage.savePayload(text); CollectionMobileSettingsRepository.onProfileChanged() }
            "metadata_language_v1" -> {
                val language = value["language"]?.jsonPrimitive?.contentOrNull
                    ?: error("Langue des métadonnées manquante")
                require(language.length <= 35 && (language.isEmpty() || language.matches(Regex("[A-Za-z0-9-]+"))))
                TmdbSettingsRepository.setLanguage(language)
            }
            "visual_custom_poster_v1" -> {
                CustomPosterUrlStorage.savePattern(value["pattern"]?.jsonPrimitive?.content?.ifBlank { null })
                CustomPosterUrlStorage.saveEnabledScreens(if (value["allScreens"]?.jsonPrimitive?.booleanOrNull == true) null
                    else value["screens"]?.jsonArray.orEmpty().map { it.jsonPrimitive.content }.toSet())
                CustomPosterUrlRepository.onProfileChanged()
                com.kovelyx.app.features.collection.FolderDetailRepository.applyCurrentPosterSettings()
            }
        }
        HomeRepository.applyCurrentSettings()
    }
}
