package com.kovelyx.app.features.watchprogress

import com.kovelyx.app.features.details.MetaDetailsRepository
import com.kovelyx.app.features.details.nextReleasedEpisodeAfter
import com.kovelyx.app.features.shuffle.EpisodeShuffleRepository
import com.kovelyx.app.features.shuffle.ShuffleSurface
import com.kovelyx.app.features.shuffle.shuffleEpisodeProgress
import com.kovelyx.app.features.shuffle.watchedShuffleEpisodes
import com.kovelyx.app.features.profiles.ProfileRepository
import com.kovelyx.app.features.watched.WatchedRepository

object ResumePromptRepository {

    fun markPlayerEntered(videoId: String) {
        ResumePromptStorage.saveWasInPlayer(true)
        ResumePromptStorage.saveLastPlayerVideoId(videoId)
    }

    fun markPlayerExitedNormally() {
        ResumePromptStorage.saveWasInPlayer(false)
        ResumePromptStorage.saveLastPlayerVideoId(null)
    }

    suspend fun consumeResumePrompt(): ContinueWatchingItem? {
        val profile = ProfileRepository.activeProfileId
        val wasInPlayer = ResumePromptStorage.loadWasInPlayer()
        if (!wasInPlayer) return null

        val videoId = ResumePromptStorage.loadLastPlayerVideoId()
        ResumePromptStorage.saveWasInPlayer(false)
        ResumePromptStorage.saveLastPlayerVideoId(null)

        if (videoId.isNullOrBlank()) return null

        WatchProgressRepository.ensureLoaded()
        if (profile != ProfileRepository.activeProfileId) return null
        val entry = WatchProgressRepository.progressForVideo(videoId) ?: return null

        if (entry.isResumable) {
            return entry.toContinueWatchingItem()
        }

        if (!entry.isEpisode) return null

        val meta = MetaDetailsRepository.fetch(
            type = entry.parentMetaType,
            id = entry.parentMetaId,
        ) ?: return null

        EpisodeShuffleRepository.ensureLoaded()
        if (profile != ProfileRepository.activeProfileId) return null
        val settings = EpisodeShuffleRepository.uiState.value.settings(meta.id, meta.type)
        val nextEpisode = if (settings.enabled) {
            WatchedRepository.ensureLoaded()
            if (profile != ProfileRepository.activeProfileId) return null
            EpisodeShuffleRepository.shuffle.select(
                profile, meta.id, meta.videos, settings.includeWatched,
                watchedShuffleEpisodes(meta.id, meta.type, meta.videos, WatchedRepository.uiState.value.watchedKeys),
                shuffleEpisodeProgress(meta.id, WatchProgressRepository.uiState.value.entries),
                ShuffleSurface.PLAYBACK, current = entry.seasonNumber!! to entry.episodeNumber!!,
            )
        } else meta.nextReleasedEpisodeAfter(
            seasonNumber = entry.seasonNumber,
            episodeNumber = entry.episodeNumber,
            todayIsoDate = CurrentDateProvider.todayIsoDate(),
        )
        if (profile != ProfileRepository.activeProfileId || nextEpisode == null) return null

        return entry.toUpNextContinueWatchingItem(nextEpisode).let { item ->
            if (settings.enabled) item.copy(shufflePlayback = true, isReleaseAlert = false, isNewSeasonRelease = false)
            else item
        }
    }
}
