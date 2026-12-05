package com.kovelyx.tv.core.profile

import android.content.Context
import com.kovelyx.tv.R
import com.kovelyx.tv.data.local.ProfileDataStore
import com.kovelyx.tv.data.local.ProfileDataStoreFactory
import com.kovelyx.tv.domain.model.UserProfile
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import java.io.File
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
class ProfileManager @Inject constructor(
    private val profileDataStore: ProfileDataStore,
    private val factory: ProfileDataStoreFactory,
    private val credentialStores: Set<@JvmSuppressWildcards ProfileScopedCredentialStore>,
    @ApplicationContext private val context: Context
) {
    companion object {
        const val MAX_PROFILES = 6
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    val activeProfileId: StateFlow<Int> = profileDataStore.activeProfileId
        .stateIn(scope, SharingStarted.Eagerly, 1)

    val activeProfileReady: StateFlow<Boolean> = profileDataStore.activeProfileId
        .map { true }
        .stateIn(scope, SharingStarted.Eagerly, false)

    val hasEverSelectedProfile: StateFlow<Boolean> = profileDataStore.hasEverSelectedProfile
        .stateIn(scope, SharingStarted.Eagerly, false)

    val rememberLastProfileEnabled: StateFlow<Boolean> = profileDataStore.rememberLastProfileEnabled
        .stateIn(scope, SharingStarted.Eagerly, false)

    internal val startupProfilePreference: StateFlow<DeviceStartupPreference?> =
        profileDataStore.startupProfilePreference.map<DeviceStartupPreference, DeviceStartupPreference?> { it }
            .stateIn(scope, SharingStarted.Eagerly, null)

    val confirmExitEnabled: StateFlow<Boolean> = profileDataStore.confirmExitEnabled
        .stateIn(scope, SharingStarted.Eagerly, false)

    val startupSplashEnabled: StateFlow<Boolean> = profileDataStore.startupSplashEnabled
        .stateIn(scope, SharingStarted.Eagerly, true)

    val profiles: StateFlow<List<UserProfile>> = profileDataStore.profilesList
        .stateIn(scope, SharingStarted.Eagerly, listOf(
            UserProfile(id = 1, name = context.getString(R.string.profile_default_name, 1), avatarColorHex = "#1E88E5")
        ))

    val activeProfile: UserProfile?
        get() = profiles.value.find { it.id == activeProfileId.value }

    val isPrimaryProfileActive: Boolean
        get() = activeProfileId.value == 1

    val canCreateProfile: Boolean
        get() = profiles.value.size < MAX_PROFILES

    suspend fun setActiveProfile(id: Int) {
        val exists = profiles.value.any { it.id == id }
        if (exists) {
            profileDataStore.setActiveProfile(id)
        }
    }

    suspend fun setFixedStartupProfileEnabled(enabled: Boolean) {
        if (!enabled) {
            profileDataStore.setFixedStartupProfile(null)
            return
        }
        val profile = activeProfile ?: return
        val owner = com.kovelyx.tv.core.auth.CloudflareTvAccountClient.account?.id
        val key = deviceStartupKey(profile, owner) ?: return
        profileDataStore.setFixedStartupProfile(key)
    }

    internal fun startupKeyFor(profile: UserProfile): String? {
        val current = profiles.value.singleOrNull { it.id == profile.id && it.cloudProfileId == profile.cloudProfileId }
            ?: return null
        val owner = com.kovelyx.tv.core.auth.CloudflareTvAccountClient.account?.id
        val key = deviceStartupKey(current, owner) ?: return null
        return key.takeIf { candidate -> profiles.value.count { deviceStartupKey(it, owner) == candidate } == 1 }
    }

    internal suspend fun setFixedStartupProfileFor(profile: UserProfile, enabled: Boolean): Boolean {
        val key = startupKeyFor(profile) ?: return false
        profileDataStore.setFixedStartupProfileFor(key, enabled)
        return true
    }

    suspend fun setRememberLastProfileEnabled(enabled: Boolean) {
        profileDataStore.setRememberLastProfileEnabled(enabled)
    }

    suspend fun setConfirmExitEnabled(enabled: Boolean) {
        profileDataStore.setConfirmExitEnabled(enabled)
    }

    suspend fun setStartupSplashEnabled(enabled: Boolean) {
        profileDataStore.setStartupSplashEnabled(enabled)
    }

    suspend fun createProfile(
        name: String,
        avatarColorHex: String,
        usesPrimaryAddons: Boolean = false,
        usesPrimaryPlugins: Boolean = false,
        avatarId: String? = null
    ): UserProfile? {
        val current = profiles.value
        if (current.size >= MAX_PROFILES) return null

        val usedIds = current.map { it.id }.toSet()
        val nextId = (2..MAX_PROFILES).firstOrNull { it !in usedIds } ?: return null

        val profile = UserProfile(
            id = nextId,
            name = name.trim().ifEmpty { context.getString(R.string.profile_default_name, nextId) },
            avatarColorHex = avatarColorHex,
            usesPrimaryAddons = usesPrimaryAddons,
            usesPrimaryPlugins = usesPrimaryPlugins,
            avatarId = avatarId
        )
        factory.markProfileCreated(nextId)
        profileDataStore.upsertProfile(profile)
        profiles.first { entries -> entries.any { it.id == nextId } }
        return profile
    }

    suspend fun deleteProfile(id: Int): Boolean {
        if (id == 1) return false
        if (profiles.value.none { it.id == id }) return false
        credentialStores.forEach { store -> store.removeProfile(id) }
        deleteProfileDataAsync(id)
        profileDataStore.deleteProfile(id)
        return true
    }

    suspend fun linkCloudProfile(localId: Int, cloudUuid: String): Boolean {
        if (!cloudUuid.matches(Regex("[a-fA-F0-9-]{36}"))) return false
        val current = profiles.value.firstOrNull { it.id == localId } ?: return false
        if (profiles.value.any { it.id != localId && it.cloudProfileId == cloudUuid }) return false
        if (current.cloudProfileId == cloudUuid) return true
        return updateProfile(current.copy(cloudProfileId = cloudUuid))
    }

    suspend fun updateProfile(profile: UserProfile): Boolean {
        if (profiles.value.none { it.id == profile.id }) return false
        if (profile.cloudProfileId != null && profiles.value.any { it.id != profile.id && it.cloudProfileId == profile.cloudProfileId }) return false
        profileDataStore.upsertProfile(profile)
        return true
    }

    private suspend fun deleteProfileDataAsync(profileId: Int) = withContext(Dispatchers.IO) {
        if (profileId == 1) return@withContext

        factory.clearProfile(profileId)

        val suffixWithExtension = "_p${profileId}.preferences_pb"
        val dataStoreDir = File(context.filesDir, "datastore")
        if (dataStoreDir.exists()) {
            dataStoreDir.listFiles()?.forEach { file ->
                if (file.name.endsWith(suffixWithExtension)) {
                    file.delete()
                }
            }
        }

        val pluginCodeDir = File(context.filesDir, "plugin_code_p${profileId}")
        if (pluginCodeDir.exists()) {
            pluginCodeDir.deleteRecursively()
        }
    }
}
