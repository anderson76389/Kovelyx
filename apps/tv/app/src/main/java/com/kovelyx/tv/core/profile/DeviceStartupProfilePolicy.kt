package com.kovelyx.tv.core.profile

import com.kovelyx.tv.domain.model.UserProfile

internal data class DeviceStartupPreference(
    val fixedKey: String?,
    val rememberLast: Boolean,
    val hasSelected: Boolean,
)

internal fun deviceStartupKey(profile: UserProfile, owner: String?): String? =
    if (owner == null) {
        if (profile.cloudProfileId == null) "local:${profile.id}" else null
    } else profile.cloudProfileId?.let { "account:$owner:$it" }

/** Missing links, duplicate UUIDs and unknown PIN state must never open another profile. */
internal fun resolveDeviceStartupProfile(
    profiles: List<UserProfile>,
    preference: DeviceStartupPreference?,
    activeProfileId: Int,
    owner: String?,
    pinStates: Map<Int, Boolean>?,
): UserProfile? {
    if (preference == null) return null
    val profile = if (preference.fixedKey != null) {
        profiles.singleOrNull { deviceStartupKey(it, owner) == preference.fixedKey }
    } else if (preference.rememberLast && preference.hasSelected) {
        profiles.singleOrNull { it.id == activeProfileId }
    } else null
    profile ?: return null
    val key = deviceStartupKey(profile, owner) ?: return null
    if (profiles.count { deviceStartupKey(it, owner) == key } != 1) return null
    if (owner != null && pinStates?.get(profile.id) != false) return null
    return profile
}
