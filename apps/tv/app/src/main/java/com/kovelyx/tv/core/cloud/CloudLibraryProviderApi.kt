package com.kovelyx.tv.core.cloud

import com.kovelyx.tv.core.debrid.DebridProvider

interface CloudLibraryProviderApi {
    val provider: DebridProvider

    /** True when the last listing left items out for now; a later refresh adds them. */
    val hasPendingItems: Boolean get() = false

    suspend fun listItems(apiKey: String): Result<List<CloudLibraryItem>>

    suspend fun resolvePlayback(
        apiKey: String,
        item: CloudLibraryItem,
        file: CloudLibraryFile
    ): CloudLibraryPlaybackResult
}
