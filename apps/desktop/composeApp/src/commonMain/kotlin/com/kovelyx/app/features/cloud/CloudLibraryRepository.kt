package com.kovelyx.app.features.cloud

import com.kovelyx.app.features.debrid.DebridProviderCapability
import com.kovelyx.app.features.debrid.DebridProviders
import com.kovelyx.app.features.debrid.DebridServiceCredential
import com.kovelyx.app.features.debrid.DebridSettingsRepository
import com.kovelyx.app.features.debrid.supports
import com.kovelyx.app.features.profiles.ProfileRepository
import com.kovelyx.debrid.DebridFailure
import com.kovelyx.debrid.debridFailure
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import kotlinx.coroutines.launch
import nuvio.composeapp.generated.resources.Res
import nuvio.composeapp.generated.resources.cloud_library_playback_disabled
import nuvio.composeapp.generated.resources.cloud_library_provider_unavailable
import nuvio.composeapp.generated.resources.debrid_key_refused
import nuvio.composeapp.generated.resources.debrid_premium_required
import nuvio.composeapp.generated.resources.debrid_service_unreachable
import org.jetbrains.compose.resources.getString

internal class CloudLibraryStore(
    private val credentialsProvider: suspend () -> List<DebridServiceCredential>,
    private val providerApis: List<CloudLibraryProviderApi>,
) {
    fun hasPendingItems(state: CloudLibraryUiState): Boolean = state.providers.any { provider ->
        providerApis.any { it.provider.id == provider.providerId && it.hasPendingItems }
    }

    suspend fun refresh(): CloudLibraryUiState = refresh(credentialsProvider())

    suspend fun refresh(connectionCredentials: List<DebridServiceCredential>): CloudLibraryUiState {
        val credentials = connectionCredentials
            .filter { credential -> credential.provider.supports(DebridProviderCapability.CloudLibrary) }

        val providerStates = credentials.map { credential ->
            val api = providerApis.firstOrNull { it.provider.id == credential.provider.id }
            if (api == null) {
                return@map CloudLibraryProviderState(
                    provider = credential.provider,
                    errorMessage = getString(
                        Res.string.cloud_library_provider_unavailable,
                        credential.provider.displayName,
                    ),
                )
            }

            api.listItems(credential.apiKey)
                .fold(
                    onSuccess = { items ->
                        CloudLibraryProviderState(
                            provider = credential.provider,
                            items = items,
                        )
                    },
                    onFailure = { error ->
                        if (error is CancellationException) throw error
                        CloudLibraryProviderState(
                            provider = credential.provider,
                            errorMessage = error.toCloudLibraryMessage(),
                        )
                    },
                )
        }

        return CloudLibraryUiState(
            isLoaded = true,
            isRefreshing = false,
            providers = providerStates,
        )
    }

    suspend fun resolvePlayback(
        item: CloudLibraryItem,
        file: CloudLibraryFile,
    ): CloudLibraryPlaybackResult {
        if (!file.playable) return CloudLibraryPlaybackResult.NotPlayable
        val credential = credentialsProvider()
            .firstOrNull { credential -> credential.provider.id == item.providerId }
            ?: return CloudLibraryPlaybackResult.MissingCredentials
        val api = providerApis.firstOrNull { it.provider.id == item.providerId }
            ?: return CloudLibraryPlaybackResult.Failed()
        file.playbackUrl?.takeIf { item.providerId != DebridProviders.ALL_DEBRID_ID && it.isNotBlank() }?.let { url ->
            return CloudLibraryPlaybackResult.Success(
                url = url,
                filename = file.name.takeIf { it.isNotBlank() },
                videoSizeBytes = file.sizeBytes,
            )
        }
        return api.resolvePlayback(
            apiKey = credential.apiKey,
            item = item,
            file = file,
        )
    }
}

// Item IDs of these services only mean something for the account that listed them.
private val accountScopedProviderIds = setOf(DebridProviders.ALL_DEBRID_ID, DebridProviders.REAL_DEBRID_ID)

/** Always a readable sentence: a blank message would show a failed account as an empty library. */
private suspend fun Throwable.toCloudLibraryMessage(): String = when (debridFailure()) {
    DebridFailure.KeyRejected -> getString(Res.string.debrid_key_refused)
    DebridFailure.PremiumRequired -> getString(Res.string.debrid_premium_required)
    DebridFailure.Unavailable -> getString(Res.string.debrid_service_unreachable)
}

private const val CLOUD_LIBRARY_FOLLOW_UPS = 10
private const val CLOUD_LIBRARY_FOLLOW_UP_DELAY_MS = 60_000L

object CloudLibraryRepository {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val store = CloudLibraryStore(
        credentialsProvider = {
            DebridSettingsRepository.ensureLoaded()
            DebridProviders.configuredServices(DebridSettingsRepository.snapshot())
        },
        providerApis = CloudLibraryProviderApis.all(),
    )
    private val _uiState = MutableStateFlow(CloudLibraryUiState())
    private var loadedContext: CloudConnectionContext? = null
    private var requestedContext: CloudConnectionContext? = null
    private var refreshJob: Job? = null
    private val requestRevision = MutableStateFlow(0L)
    val uiState = _uiState.asStateFlow()

    /** Called when the local workspace switches; never display the preceding profile's files. */
    fun onProfileChanged() {
        requestRevision.update { it + 1 }
        refreshJob?.cancel()
        loadedContext = null
        requestedContext = null
        _uiState.value = CloudLibraryUiState()
    }

    fun ensureLoaded() {
        val connection = connectionContext()
        if (!connection.enabled) {
            disableLibrary()
            return
        }
        val current = _uiState.value
        if (current.isRefreshing && requestedContext == connection) return
        if (!current.isLoaded || loadedContext != connection) refresh()
    }

    fun refresh() {
        val connection = connectionContext()
        if (!connection.enabled) {
            disableLibrary()
            return
        }
        refreshJob?.cancel()
        val revision = startRefresh(connection)
        refreshJob = scope.launch {
            val refreshed = store.refresh(connection.credentials)
            if (acceptRefresh(connection, revision, refreshed)) completeLargeLibrary(connection, revision, refreshed)
        }
    }

    /** A very large account is read over several minutes because of the service's rate limit. */
    private suspend fun completeLargeLibrary(
        connection: CloudConnectionContext, revision: Long, first: CloudLibraryUiState,
    ) {
        var current = first
        repeat(CLOUD_LIBRARY_FOLLOW_UPS) {
            if (!store.hasPendingItems(current)) return
            delay(CLOUD_LIBRARY_FOLLOW_UP_DELAY_MS)
            val next = store.refresh(connection.credentials)
            // A brief outage must not replace the files already shown.
            if (next.providers.any { it.errorMessage != null }) return
            if (!acceptRefresh(connection, revision, next)) return
            current = next
        }
    }

    private fun disableLibrary() {
        onProfileChanged()
        _uiState.value = CloudLibraryUiState(isLoaded = true, isEnabled = false)
    }

    private fun startRefresh(connection: CloudConnectionContext): Long {
        val revision = requestRevision.updateAndGet { it + 1 }
        requestedContext = connection
        _uiState.update { current ->
            if (loadedContext != connection) CloudLibraryUiState(isEnabled = true, isRefreshing = true)
            else current.copy(
                isEnabled = true,
                isRefreshing = true,
                providers = current.providers.map { it.copy(isLoading = true, errorMessage = null) },
            )
        }
        return revision
    }

    private fun acceptRefresh(
        connection: CloudConnectionContext, revision: Long, refreshed: CloudLibraryUiState,
    ): Boolean {
        if (requestRevision.value != revision || connectionContext() != connection) return false
        loadedContext = connection
        _uiState.update { current ->
            if (requestRevision.value == revision && connectionContext() == connection) refreshed else current
        }
        return requestRevision.value == revision && connectionContext() == connection
    }

    suspend fun findPlaybackTargetForProgress(
        contentId: String,
        videoId: String,
    ): CloudLibraryPlaybackTarget? =
        when (val result = findPlaybackTargetForProgressResult(contentId = contentId, videoId = videoId)) {
            is CloudLibraryPlaybackTargetLookupResult.Found -> result.target
            CloudLibraryPlaybackTargetLookupResult.Disabled,
            is CloudLibraryPlaybackTargetLookupResult.NotConnected,
            CloudLibraryPlaybackTargetLookupResult.NotFound,
            -> null
        }

    suspend fun findPlaybackTargetForProgressResult(
        contentId: String,
        videoId: String,
    ): CloudLibraryPlaybackTargetLookupResult {
        val connection = connectionContext()
        if (!connection.enabled) {
            disableLibrary()
            return CloudLibraryPlaybackTargetLookupResult.Disabled
        }

        val providerId = cloudLibraryProviderId(contentId)
            .ifBlank { cloudLibraryProviderId(videoId) }
        val connectedCredentials = connection.credentials
        if (connectedCredentials.isEmpty()) {
            return CloudLibraryPlaybackTargetLookupResult.NotConnected(
                providerName = providerId.takeIf { it.isNotBlank() }?.let(DebridProviders::displayName),
            )
        }
        if (
            providerId.isNotBlank() &&
            connectedCredentials.none { credential -> credential.provider.id.equals(providerId, ignoreCase = true) }
        ) {
            return CloudLibraryPlaybackTargetLookupResult.NotConnected(
                providerName = DebridProviders.displayName(providerId),
            )
        }

        if (loadedContext == connection) {
            _uiState.value.findPlaybackTargetForProgress(
                contentId = contentId,
                videoId = videoId,
            )?.let { target -> return CloudLibraryPlaybackTargetLookupResult.Found(target) }
        }

        val refreshed = refreshNow(connection)
        val refreshedTarget = refreshed.findPlaybackTargetForProgress(
            contentId = contentId,
            videoId = videoId,
        )
        return if (refreshedTarget != null) {
            CloudLibraryPlaybackTargetLookupResult.Found(refreshedTarget)
        } else {
            CloudLibraryPlaybackTargetLookupResult.NotFound
        }
    }

    suspend fun resolvePlayback(
        item: CloudLibraryItem,
        file: CloudLibraryFile,
    ): CloudLibraryPlaybackResult {
        val connection = connectionContext()
        if (!connection.enabled) {
            return CloudLibraryPlaybackResult.Failed(getString(Res.string.cloud_library_playback_disabled))
        }
        if (item.providerId in accountScopedProviderIds && loadedContext != connection) {
            return CloudLibraryPlaybackResult.MissingCredentials
        }
        val result = store.resolvePlayback(item, file)
        if (connectionContext() != connection) return CloudLibraryPlaybackResult.MissingCredentials
        return result
    }

    private fun connectionContext(): CloudConnectionContext {
        val settings = DebridSettingsRepository.snapshot()
        return CloudConnectionContext(
            profileId = ProfileRepository.activeProfileId,
            enabled = settings.cloudLibraryEnabled,
            credentials = DebridProviders.configuredServices(settings)
                .filter { settings.cloudLibraryEnabled && it.provider.supports(DebridProviderCapability.CloudLibrary) },
        )
    }

    private suspend fun refreshNow(connection: CloudConnectionContext): CloudLibraryUiState {
        refreshJob?.cancel()
        val revision = startRefresh(connection)
        val refreshed = store.refresh(connection.credentials)
        return if (acceptRefresh(connection, revision, refreshed)) refreshed
        else CloudLibraryUiState(isLoaded = false)
    }

    // Private in-memory identity only; never serialized or logged.
    private data class CloudConnectionContext(
        val profileId: Int,
        val enabled: Boolean,
        val credentials: List<DebridServiceCredential>,
    )

}

internal fun CloudLibraryUiState.findPlaybackTargetForProgress(
    contentId: String,
    videoId: String,
): CloudLibraryPlaybackTarget? {
    val normalizedContentId = contentId.trim()
    val normalizedVideoId = videoId.trim()
    if (normalizedContentId.isBlank()) return null

    val matchingItems = items.filter { item -> item.stableKey == normalizedContentId }
    if (matchingItems.isEmpty()) return null

    for (item in matchingItems) {
        val exactFile = item.playableFiles.firstOrNull { file ->
            item.playbackVideoId(file) == normalizedVideoId
        }
        if (exactFile != null) {
            return CloudLibraryPlaybackTarget(item = item, file = exactFile)
        }
    }

    val singleItem = matchingItems.singleOrNull() ?: return null
    val singleFile = singleItem.playableFiles.singleOrNull() ?: return null
    return CloudLibraryPlaybackTarget(item = singleItem, file = singleFile)
}
