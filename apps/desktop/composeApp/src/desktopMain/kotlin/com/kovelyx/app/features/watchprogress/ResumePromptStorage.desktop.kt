package com.kovelyx.app.features.watchprogress

import com.kovelyx.app.core.storage.DesktopStorage
import com.kovelyx.app.core.storage.ProfileScopedKey

internal actual object ResumePromptStorage {
    private val store = DesktopStorage.store("nuvio_resume_prompt")

    actual fun loadWasInPlayer(): Boolean =
        store.getBoolean(ProfileScopedKey.of("was_in_player")) ?: false

    actual fun saveWasInPlayer(value: Boolean) {
        store.putBoolean(ProfileScopedKey.of("was_in_player"), value)
    }

    actual fun loadLastPlayerVideoId(): String? =
        store.getString(ProfileScopedKey.of("last_player_video_id"))

    actual fun saveLastPlayerVideoId(videoId: String?) {
        store.putString(ProfileScopedKey.of("last_player_video_id"), videoId?.takeIf { it.isNotBlank() })
    }
}
