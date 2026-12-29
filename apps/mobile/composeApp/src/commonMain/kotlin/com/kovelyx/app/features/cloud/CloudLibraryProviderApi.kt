package com.kovelyx.app.features.cloud

import com.kovelyx.app.features.debrid.DebridProvider
import com.kovelyx.app.features.debrid.DebridProviders

internal interface CloudLibraryProviderApi {
    val provider: DebridProvider

    /** True when the last listing left items out for now; a later refresh adds them. */
    val hasPendingItems: Boolean get() = false

    suspend fun listItems(apiKey: String): Result<List<CloudLibraryItem>>

    suspend fun resolvePlayback(
        apiKey: String,
        item: CloudLibraryItem,
        file: CloudLibraryFile,
    ): CloudLibraryPlaybackResult
}

internal object CloudLibraryProviderApis {
    private val registered = listOf(
        AllDebridCloudLibraryProviderApi(),
        RealDebridCloudLibraryProviderApi(),
        TorboxCloudLibraryProviderApi(),
        PremiumizeCloudLibraryProviderApi(),
    )

    fun all(): List<CloudLibraryProviderApi> = registered

    fun apiFor(providerId: String?): CloudLibraryProviderApi? {
        val normalized = DebridProviders.byId(providerId)?.id ?: return null
        return registered.firstOrNull { it.provider.id == normalized }
    }
}
