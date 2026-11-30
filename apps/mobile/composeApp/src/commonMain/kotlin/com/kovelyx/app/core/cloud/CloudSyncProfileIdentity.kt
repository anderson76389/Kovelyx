package com.kovelyx.app.core.cloud

/** A delayed snapshot is usable only by its original, unambiguously linked profile. */
internal fun cloudSyncMatchesProfile(
    owner: String,
    currentOwner: String?,
    profileId: Int,
    activeProfileId: Int,
    cloudId: String,
    links: List<Pair<Int, String>>,
): Boolean =
    owner.isNotBlank() && owner == currentOwner &&
        profileId == activeProfileId && cloudId.isNotBlank() &&
        links.count { it.second == cloudId } == 1 &&
        links.count { it.first == profileId } == 1 &&
        (profileId to cloudId) in links
