package com.kovelyx.tv.data.local

import android.content.Context
import dagger.hilt.android.qualifiers.ApplicationContext
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.PBEKeySpec
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.json.Json

/** Lock state of one cloud profile, as last confirmed by the account server on this TV. */
@Serializable
internal data class OfflineProfilePin(
    val enabled: Boolean,
    val salt: String = "",
    val digest: String = "",
    val failedAttempts: Int = 0,
    val lockedUntilEpochMs: Long = 0L,
)

sealed interface OfflinePinResult {
    data object Unlocked : OfflinePinResult
    data class Refused(val retryAfterSeconds: Int) : OfflinePinResult

    /** This code was never verified online on this TV, so it cannot be checked. */
    data object Unknown : OfflinePinResult
}

private const val FREE_ATTEMPTS = 5
private const val FIRST_LOCK_MS = 30_000L
private const val MAX_LOCK_MS = 15 * 60_000L

/** Moving the clock back never extends the wait beyond the longest lock. */
internal fun OfflineProfilePin.retryAfterSeconds(nowEpochMs: Long): Int {
    val remaining = (lockedUntilEpochMs - nowEpochMs).coerceAtMost(MAX_LOCK_MS)
    return if (remaining <= 0L) 0 else ((remaining + 999L) / 1000L).toInt()
}

/** From the fifth wrong code: 30 s, then twice as long each time, up to 15 minutes. */
internal fun OfflineProfilePin.afterFailure(nowEpochMs: Long): OfflineProfilePin {
    val attempts = (failedAttempts + 1).coerceAtMost(1000)
    val extra = attempts - FREE_ATTEMPTS
    if (extra < 0) return copy(failedAttempts = attempts, lockedUntilEpochMs = 0L)
    val lock = (FIRST_LOCK_MS shl extra.coerceAtMost(5)).coerceAtMost(MAX_LOCK_MS)
    return copy(failedAttempts = attempts, lockedUntilEpochMs = nowEpochMs + lock)
}

internal fun rememberedPin(profileId: String, pin: String, salt: String = newPinSalt()): OfflineProfilePin =
    OfflineProfilePin(enabled = true, salt = salt, digest = pinDigest(profileId, pin, salt))

/** Returns the answer and the state to save, so a wrong code is always counted. */
internal fun OfflineProfilePin?.check(profileId: String, pin: String, nowEpochMs: Long): Pair<OfflinePinResult, OfflineProfilePin?> {
    if (this == null || !enabled || digest.isEmpty() || salt.isEmpty()) return OfflinePinResult.Unknown to this
    val wait = retryAfterSeconds(nowEpochMs)
    if (wait > 0) return OfflinePinResult.Refused(wait) to this
    val matches = MessageDigest.isEqual(
        digest.toByteArray(Charsets.US_ASCII), pinDigest(profileId, pin, salt).toByteArray(Charsets.US_ASCII),
    )
    if (matches) return OfflinePinResult.Unlocked to copy(failedAttempts = 0, lockedUntilEpochMs = 0L)
    val updated = afterFailure(nowEpochMs)
    return OfflinePinResult.Refused(updated.retryAfterSeconds(nowEpochMs)) to updated
}

/** Keep a known code only while its profile is still protected. */
internal fun mergePinFlags(
    saved: Map<String, OfflineProfilePin>,
    flags: Map<String, Boolean>,
): Map<String, OfflineProfilePin> = flags.mapValues { (id, enabled) ->
    if (enabled) saved[id]?.copy(enabled = true) ?: OfflineProfilePin(enabled = true)
    else OfflineProfilePin(enabled = false)
}

private fun newPinSalt(): String = ByteArray(16).also { SecureRandom().nextBytes(it) }.toHex()

private fun pinDigest(profileId: String, pin: String, salt: String): String {
    val spec = PBEKeySpec(pin.toCharArray(), "$profileId:$salt".toByteArray(Charsets.UTF_8), 10_000, 256)
    return SecretKeyFactory.getInstance("PBKDF2WithHmacSHA1").generateSecret(spec).encoded.toHex()
}

private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

/** Private to the app and bound to one account. Codes are never stored, only a salted digest. */
@Singleton
class OfflineProfilePinStore @Inject constructor(
    @param:ApplicationContext private val context: Context
) {
    private val preferences by lazy { context.getSharedPreferences("offline_profile_pins", Context.MODE_PRIVATE) }
    private val json = Json { ignoreUnknownKeys = true }
    private val serializer = MapSerializer(String.serializer(), OfflineProfilePin.serializer())

    /** Null when the server never confirmed the locks of this account on this TV. */
    @Synchronized
    fun flags(accountId: String): Map<String, Boolean>? = read(accountId)?.mapValues { it.value.enabled }

    @Synchronized
    fun saveFlags(accountId: String, flags: Map<String, Boolean>) =
        write(accountId, mergePinFlags(read(accountId).orEmpty(), flags))

    @Synchronized
    fun remember(accountId: String, profileId: String, pin: String) =
        write(accountId, read(accountId).orEmpty() + (profileId to rememberedPin(profileId, pin)))

    @Synchronized
    fun forget(accountId: String, profileId: String) =
        write(accountId, read(accountId).orEmpty() + (profileId to OfflineProfilePin(enabled = false)))

    @Synchronized
    fun verify(accountId: String, profileId: String, pin: String): OfflinePinResult {
        val saved = read(accountId).orEmpty()
        val (result, updated) = saved[profileId].check(profileId, pin, System.currentTimeMillis())
        if (updated != null && updated != saved[profileId]) write(accountId, saved + (profileId to updated))
        return result
    }

    private fun read(accountId: String): Map<String, OfflineProfilePin>? {
        if (preferences.getString(KEY_ACCOUNT, null) != accountId) return null
        val raw = preferences.getString(KEY_PROFILES, null) ?: return null
        return runCatching { json.decodeFromString(serializer, raw) }.getOrNull()
    }

    private fun write(accountId: String, profiles: Map<String, OfflineProfilePin>) {
        // Synchronous: closing the app right after a wrong code must not erase the attempt.
        preferences.edit().putString(KEY_ACCOUNT, accountId)
            .putString(KEY_PROFILES, json.encodeToString(serializer, profiles)).commit()
    }

    private companion object {
        const val KEY_ACCOUNT = "account"
        const val KEY_PROFILES = "profiles"
    }
}
