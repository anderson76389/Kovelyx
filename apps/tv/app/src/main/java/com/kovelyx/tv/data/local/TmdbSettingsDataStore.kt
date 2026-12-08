package com.kovelyx.tv.data.local

import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import com.kovelyx.tv.core.profile.ProfileManager
import com.kovelyx.tv.domain.model.TmdbSettings
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
class TmdbSettingsDataStore @Inject constructor(
    private val factory: ProfileDataStoreFactory,
    private val profileManager: ProfileManager
) {
    companion object {
        private const val FEATURE = "tmdb_settings"
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private fun store(profileId: Int = profileManager.activeProfileId.value) =
        factory.get(profileId, FEATURE)

    private val enabledKey = booleanPreferencesKey("tmdb_enabled")
    private val modernHomeEnabledKey = booleanPreferencesKey("tmdb_modern_home_enabled")
    private val enrichContinueWatchingKey = booleanPreferencesKey("tmdb_enrich_continue_watching")
    private val languageKey = stringPreferencesKey("tmdb_language")
    private val useArtworkKey = booleanPreferencesKey("tmdb_use_artwork")
    private val useBasicInfoKey = booleanPreferencesKey("tmdb_use_basic_info")
    private val useDetailsKey = booleanPreferencesKey("tmdb_use_details")
    private val useCreditsKey = booleanPreferencesKey("tmdb_use_credits")
    private val useProductionsKey = booleanPreferencesKey("tmdb_use_productions")
    private val useNetworksKey = booleanPreferencesKey("tmdb_use_networks")
    private val useEpisodesKey = booleanPreferencesKey("tmdb_use_episodes")
    private val useTrailersKey = booleanPreferencesKey("tmdb_use_trailers")
    private val useMoreLikeThisKey = booleanPreferencesKey("tmdb_use_more_like_this")
    private val useCollectionsKey = booleanPreferencesKey("tmdb_use_collections")

    val settings: StateFlow<TmdbSettings> = profileManager.activeProfileId.flatMapLatest { pid ->
        factory.get(pid, FEATURE).data.map { prefs ->
            TmdbSettings(
                enabled = prefs[enabledKey] ?: false,
                modernHomeEnabled = prefs[modernHomeEnabledKey] ?: false,
                enrichContinueWatching = prefs[enrichContinueWatchingKey] ?: true,
                language = prefs[languageKey] ?: "fr",
                useArtwork = prefs[useArtworkKey] ?: true,
                useBasicInfo = prefs[useBasicInfoKey] ?: true,
                useDetails = prefs[useDetailsKey] ?: true,
                useCredits = prefs[useCreditsKey] ?: true,
                useProductions = prefs[useProductionsKey] ?: true,
                useNetworks = prefs[useNetworksKey] ?: true,
                useEpisodes = prefs[useEpisodesKey] ?: true,
                useTrailers = prefs[useTrailersKey] ?: true,
                useMoreLikeThis = prefs[useMoreLikeThisKey] ?: true,
                useCollections = prefs[useCollectionsKey] ?: true
            )
        }
    }.stateIn(scope, SharingStarted.Eagerly, TmdbSettings())

    suspend fun catalogueApiKey(): String {
        val builtIn = com.kovelyx.tv.BuildConfig.TMDB_API_KEY
        if (builtIn.isNotBlank()) return builtIn
        val client = com.kovelyx.tv.core.auth.CloudflareTvAccountClient
        val account = client.account ?: error("Compte Kovelyx non connecté")
        val profile = profileManager.activeProfile ?: error("Profil indisponible")
        val id = profile.cloudProfileId?.takeIf { it.isNotBlank() } ?: error("Profil cloud non encore synchronisé")
        val key = client.catalogueTmdbKey(id)
        check(client.account == account && profileManager.activeProfile?.id == profile.id &&
            profileManager.activeProfile?.cloudProfileId == id) { "Profil modifié" }
        return key ?: error("Clé TMDB absente : sur le PC, ouvrez TMDB puis Partager la clé avec ce profil.")
    }

    suspend fun setEnabled(enabled: Boolean) {
        store().edit { it[enabledKey] = enabled }
    }

    suspend fun setModernHomeEnabled(enabled: Boolean) {
        store().edit { it[modernHomeEnabledKey] = enabled }
    }

    suspend fun setEnrichContinueWatching(enabled: Boolean) {
        store().edit { it[enrichContinueWatchingKey] = enabled }
    }

    suspend fun setLanguage(language: String) {
        store().edit { it[languageKey] = language.ifBlank { "fr" } }
    }

    suspend fun setUseArtwork(enabled: Boolean) {
        store().edit { it[useArtworkKey] = enabled }
    }

    suspend fun setUseBasicInfo(enabled: Boolean) {
        store().edit { it[useBasicInfoKey] = enabled }
    }

    suspend fun setUseDetails(enabled: Boolean) {
        store().edit { it[useDetailsKey] = enabled }
    }

    suspend fun setUseCredits(enabled: Boolean) {
        store().edit { it[useCreditsKey] = enabled }
    }

    suspend fun setUseProductions(enabled: Boolean) {
        store().edit { it[useProductionsKey] = enabled }
    }

    suspend fun setUseNetworks(enabled: Boolean) {
        store().edit { it[useNetworksKey] = enabled }
    }

    suspend fun setUseEpisodes(enabled: Boolean) {
        store().edit { it[useEpisodesKey] = enabled }
    }

    suspend fun setUseTrailers(enabled: Boolean) {
        store().edit { it[useTrailersKey] = enabled }
    }

    suspend fun setUseMoreLikeThis(enabled: Boolean) {
        store().edit { it[useMoreLikeThisKey] = enabled }
    }

    suspend fun setUseCollections(enabled: Boolean) {
        store().edit { it[useCollectionsKey] = enabled }
    }
}
