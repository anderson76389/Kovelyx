package com.kovelyx.app.features.profiles

import kotlin.random.Random
import kotlinx.serialization.Serializable

@Serializable
internal data class CachedProfilePinPayload(
    val salt: String,
    val digest: String,
    val profileUpdatedAt: String = "",
    val profileId: String = "",
    val failedAttempts: Int = 0,
    val lockedUntilEpochMs: Long = 0L,
)

private const val FREE_OFFLINE_PIN_ATTEMPTS = 5
private const val FIRST_OFFLINE_PIN_LOCK_MS = 30_000L
private const val MAX_OFFLINE_PIN_LOCK_MS = 15 * 60_000L

/** Seconds to wait before the next offline attempt. Moving the clock back never extends the wait. */
internal fun CachedProfilePinPayload.retryAfterSeconds(nowEpochMs: Long): Int {
    val remaining = (lockedUntilEpochMs - nowEpochMs).coerceAtMost(MAX_OFFLINE_PIN_LOCK_MS)
    return if (remaining <= 0L) 0 else ((remaining + 999L) / 1000L).toInt()
}

/** From the fifth wrong code: 30 s, then twice as long each time, up to 15 minutes. */
internal fun CachedProfilePinPayload.afterFailure(nowEpochMs: Long): CachedProfilePinPayload {
    val attempts = (failedAttempts + 1).coerceAtMost(1000)
    val extra = attempts - FREE_OFFLINE_PIN_ATTEMPTS
    val lock = if (extra < 0) 0L else
        (FIRST_OFFLINE_PIN_LOCK_MS shl extra.coerceAtMost(5)).coerceAtMost(MAX_OFFLINE_PIN_LOCK_MS)
    return copy(failedAttempts = attempts, lockedUntilEpochMs = if (lock == 0L) 0L else nowEpochMs + lock)
}

internal fun CachedProfilePinPayload.afterSuccess(): CachedProfilePinPayload =
    copy(failedAttempts = 0, lockedUntilEpochMs = 0L)

/** Last lock flags confirmed for this account. A missing or ambiguous identity stays unknown, so locked. */
internal fun savedProfilePinStates(profiles: List<NuvioProfile>, accountId: String): Map<String, Boolean> =
    profiles.filter { it.userId == accountId && it.id.isNotBlank() }
        .groupBy { it.id }
        .mapNotNull { (id, matches) -> matches.singleOrNull()?.let { id to it.pinEnabled } }
        .toMap()

internal fun generateProfilePinSalt(): String {
    val first = Random.nextLong().toULong().toString(16)
    val second = Random.nextLong().toULong().toString(16)
    return "$first$second"
}

internal fun hashProfilePin(profileIndex: Int, salt: String, pin: String): String =
    ProfilePinCrypto.sha256Hex("profile:$profileIndex:$salt:$pin")
