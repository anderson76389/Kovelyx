package com.kovelyx.tv.core.sync

import com.kovelyx.tv.core.auth.CloudflareTvAccountClient
import com.kovelyx.tv.core.profile.ProfileManager
import com.kovelyx.tv.data.local.OfflinePinResult
import com.kovelyx.tv.data.local.OfflineProfilePinStore
import com.kovelyx.tv.data.remote.cloud.ProfilePinVerifyResult
import com.kovelyx.tv.domain.model.UserProfile
import java.io.IOException
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val PROFILE_PULL_MIN_INTERVAL_MS = 10_000L

internal data class ProfilePullFreshness(
    val userId: String? = null,
    val pulledAtMs: Long = 0L
) {
    fun isRecent(candidateUserId: String, nowMs: Long): Boolean =
        userId == candidateUserId && pulledAtMs > 0L &&
            nowMs >= pulledAtMs && nowMs - pulledAtMs < PROFILE_PULL_MIN_INTERVAL_MS
}

sealed class SetProfilePinResult {
    object Success : SetProfilePinResult()
    object CurrentPinRequired : SetProfilePinResult()
    data class Failure(val throwable: Throwable) : SetProfilePinResult()
}

/** The account server is unreachable and this code was never verified on this TV. */
class ProfilePinNeedsServerException : Exception()

/** Profiles and PIN locks are owned solely by the private Kovelyx Cloudflare worker. */
@Singleton
class ProfileSyncService @Inject constructor(
    private val profileManager: ProfileManager,
    private val offlinePins: OfflineProfilePinStore,
) {
    suspend fun pushToRemote(): Result<Unit> = Result.success(Unit)

    suspend fun pullFromRemote(force: Boolean = false): Result<List<UserProfile>> =
        Result.success(profileManager.profiles.value)

    /** The caller must use CloudflareTvAccountClient.deleteCloudProfile, with remote acknowledgement. */
    suspend fun deleteProfileData(profileId: Int): Result<Unit> =
        Result.failure(UnsupportedOperationException("Utiliser la suppression de profil Cloudflare confirmée"))

    /**
     * Without an answer from the server, the last locks it confirmed keep protecting the
     * profiles. A profile missing from the result stays unknown, so it never opens by itself.
     */
    suspend fun pullProfileLockStates(): Result<Map<Int, Boolean>> = runCatching {
        val accountId = CloudflareTvAccountClient.account?.id ?: error("Compte Kovelyx non connecté")
        val flags = withContext(Dispatchers.IO) {
            val saved = offlinePins.flags(accountId)
            if (saved != null && !CloudflareTvAccountClient.sessionVerified.value) saved else try {
                CloudflareTvAccountClient.cloudProfilePinStates().also { offlinePins.saveFlags(accountId, it) }
            } catch (error: IOException) {
                saved ?: throw error
            }
        }
        com.kovelyx.tv.core.profile.resolveOwnedProfilePinStates(profileManager.profiles.value, flags)
    }

    suspend fun setProfilePin(profileId: Int, pin: String, currentPin: String? = null): SetProfilePinResult =
        try {
            val uuid = profileManager.profiles.value.firstOrNull { it.id == profileId }?.cloudProfileId
                ?: error("Profil Cloudflare non lié")
            if (CloudflareTvAccountClient.setCloudProfilePin(uuid, pin, currentPin)) {
                rememberVerifiedPin(uuid, pin)
                SetProfilePinResult.Success
            } else SetProfilePinResult.CurrentPinRequired
        } catch (error: Exception) {
            SetProfilePinResult.Failure(error)
        }

    suspend fun clearProfilePin(profileId: Int, currentPin: String? = null): Result<Unit> = runCatching {
        val uuid = profileManager.profiles.value.firstOrNull { it.id == profileId }?.cloudProfileId
            ?: error("Profil Cloudflare non lié")
        CloudflareTvAccountClient.clearCloudProfilePin(uuid, currentPin)
        withContext(Dispatchers.IO) {
            CloudflareTvAccountClient.account?.id?.let { offlinePins.forget(it, uuid) }
            Unit
        }
    }

    suspend fun verifyProfilePin(profileId: Int, pin: String): Result<ProfilePinVerifyResult> = runCatching {
        val uuid = profileManager.profiles.value.firstOrNull { it.id == profileId }?.cloudProfileId
            ?: error("Profil Cloudflare non lié")
        if (!CloudflareTvAccountClient.sessionVerified.value) return@runCatching verifyOffline(uuid, pin)
        val (unlocked, retry) = try {
            CloudflareTvAccountClient.verifyCloudProfilePin(uuid, pin)
        } catch (_: IOException) {
            return@runCatching verifyOffline(uuid, pin)
        }
        if (unlocked) rememberVerifiedPin(uuid, pin)
        ProfilePinVerifyResult(unlocked = unlocked, retryAfterSeconds = retry)
    }

    private suspend fun rememberVerifiedPin(uuid: String, pin: String) = withContext(Dispatchers.IO) {
        CloudflareTvAccountClient.account?.id?.let { offlinePins.remember(it, uuid, pin) }
        Unit
    }

    private suspend fun verifyOffline(uuid: String, pin: String): ProfilePinVerifyResult = withContext(Dispatchers.IO) {
        val accountId = CloudflareTvAccountClient.account?.id ?: error("Compte Kovelyx non connecté")
        when (val result = offlinePins.verify(accountId, uuid, pin)) {
            OfflinePinResult.Unlocked -> ProfilePinVerifyResult(unlocked = true, retryAfterSeconds = 0)
            is OfflinePinResult.Refused ->
                ProfilePinVerifyResult(unlocked = false, retryAfterSeconds = result.retryAfterSeconds)
            OfflinePinResult.Unknown -> throw ProfilePinNeedsServerException()
        }
    }
}
