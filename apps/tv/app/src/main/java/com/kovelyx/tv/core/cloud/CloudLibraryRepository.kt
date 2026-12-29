package com.kovelyx.tv.core.cloud

import android.content.Context
import com.kovelyx.debrid.DebridFailure
import com.kovelyx.debrid.debridFailure
import com.kovelyx.tv.R
import com.kovelyx.tv.core.debrid.DebridProviderCapability
import com.kovelyx.tv.core.debrid.DebridProviders
import com.kovelyx.tv.core.debrid.DebridServiceCredential
import com.kovelyx.tv.core.debrid.supports
import com.kovelyx.tv.data.local.DebridSettingsDataStore
import dagger.hilt.android.qualifiers.ApplicationContext
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first

internal val DebridFailure.messageRes: Int
    get() = when (this) {
        DebridFailure.KeyRejected -> R.string.debrid_key_refused
        DebridFailure.PremiumRequired -> R.string.debrid_premium_required
        DebridFailure.Unavailable -> R.string.debrid_service_unreachable
    }

@Singleton
class CloudLibraryRepository @Inject constructor(
    @ApplicationContext private val context: Context,
    private val dataStore: DebridSettingsDataStore,
    torboxApi: TorboxCloudLibraryProviderApi,
    premiumizeApi: PremiumizeCloudLibraryProviderApi,
    allDebridApi: AllDebridCloudLibraryProviderApi,
    realDebridApi: RealDebridCloudLibraryProviderApi,
    private val profileManager: com.kovelyx.tv.core.profile.ProfileManager
) {
    private val providerApis: List<CloudLibraryProviderApi> = listOf(allDebridApi, realDebridApi, torboxApi, premiumizeApi)

    fun hasPendingItems(state: CloudLibraryUiState): Boolean = state.providers.any { provider ->
        providerApis.any { it.provider.id == provider.provider.id && it.hasPendingItems }
    }

    suspend fun refresh(): CloudLibraryUiState {
        val settings = dataStore.settings.first()
        if (!settings.cloudLibraryEnabled) {
            return CloudLibraryUiState(isLoaded = true, isEnabled = false)
        }

        val credentials = DebridProviders.configuredServices(settings)
            .filter { credential -> credential.provider.supports(DebridProviderCapability.CloudLibrary) }

        val providerStates = credentials.map { credential ->
            val api = providerApis.firstOrNull { it.provider.id == credential.provider.id }
            if (api == null) {
                return@map CloudLibraryProviderState(
                    provider = credential.provider,
                    errorMessage = context.getString(
                        R.string.cloud_library_error_provider_unavailable,
                        credential.provider.displayName
                    )
                )
            }

            api.listItems(credential.apiKey)
                .fold(
                    onSuccess = { items ->
                        CloudLibraryProviderState(
                            provider = credential.provider,
                            items = items
                        )
                    },
                    onFailure = { error ->
                        if (error is CancellationException) throw error
                        CloudLibraryProviderState(
                            provider = credential.provider,
                            errorMessage = context.getString(error.debridFailure().messageRes)
                        )
                    }
                )
        }

        return CloudLibraryUiState(
            isLoaded = true,
            isEnabled = true,
            isRefreshing = false,
            providers = providerStates
        )
    }

    suspend fun resolvePlayback(
        item: CloudLibraryItem,
        file: CloudLibraryFile
    ): CloudLibraryPlaybackResult {
        if (!file.playable) return CloudLibraryPlaybackResult.NotPlayable
        val profileId = profileManager.activeProfileId.value
        val settings = dataStore.settings.first()
        if (!settings.cloudLibraryEnabled) {
            return CloudLibraryPlaybackResult.Failed(
                context.getString(R.string.cloud_library_error_disabled)
            )
        }
        val credential = DebridProviders.configuredServices(settings)
            .firstOrNull { credential -> credential.provider.id == item.providerId }
            ?: return CloudLibraryPlaybackResult.MissingCredentials
        val api = providerApis.firstOrNull { it.provider.id == item.providerId }
            ?: return CloudLibraryPlaybackResult.Failed()
        val result = api.resolvePlayback(
            apiKey = credential.apiKey,
            item = item,
            file = file
        )
        val current = dataStore.settings.first()
        if (profileManager.activeProfileId.value != profileId || !current.cloudLibraryEnabled ||
            current.apiKeyFor(item.providerId) != credential.apiKey) return CloudLibraryPlaybackResult.MissingCredentials
        return result
    }

    suspend fun connectedCloudCredentials(): List<DebridServiceCredential> {
        val settings = dataStore.settings.first()
        return settings
            .takeIf { it.cloudLibraryEnabled }
            ?.let(DebridProviders::configuredServices)
            .orEmpty()
            .filter { credential -> credential.provider.supports(DebridProviderCapability.CloudLibrary) }
    }
}
