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

/** Resolve the intended identity, including protected profiles for a PIN prompt. */
internal fun resolveDeviceStartupTarget(
    profiles: List<UserProfile>,
    preference: DeviceStartupPreference?,
    activeProfileId: Int,
    owner: String?,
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
    return profile
}

/** Missing links, duplicate UUIDs and unknown PIN state must never open another profile. */
internal fun resolveDeviceStartupProfile(
    profiles: List<UserProfile>,
    preference: DeviceStartupPreference?,
    activeProfileId: Int,
    owner: String?,
    pinStates: Map<Int, Boolean>?,
): UserProfile? {
    val target = resolveDeviceStartupTarget(profiles, preference, activeProfileId, owner) ?: return null
    if (owner != null && pinStates?.get(target.id) != false) return null
    return target
}

/** Only explicit flags from the owned profile list may authorize startup. */
internal fun resolveOwnedProfilePinStates(
    profiles: List<UserProfile>,
    remoteFlags: Map<String, Boolean>,
): Map<Int, Boolean> = profiles.mapNotNull { profile ->
    val uuid = profile.cloudProfileId ?: return@mapNotNull null
    if (profiles.count { it.cloudProfileId == uuid } != 1) return@mapNotNull null
    remoteFlags[uuid]?.let { profile.id to it }
}.toMap()


/** Editing another profile must not disable the currently assigned profile. */
internal fun DeviceStartupPreference.withFixedProfile(key: String, enabled: Boolean): DeviceStartupPreference =
    if (enabled) copy(fixedKey = key, rememberLast = false)
    else if (fixedKey == key) copy(fixedKey = null)
    else this
