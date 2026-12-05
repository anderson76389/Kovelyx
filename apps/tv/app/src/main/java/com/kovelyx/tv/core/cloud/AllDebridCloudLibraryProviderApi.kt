package com.kovelyx.tv.core.cloud

import com.kovelyx.tv.core.debrid.DebridProviders
import com.kovelyx.tv.core.debrid.AllDebridService
import com.kovelyx.tv.core.debrid.hasDebridVideoExtension
import com.kovelyx.debrid.AllDebridClient
import com.kovelyx.debrid.AllDebridFile
import kotlinx.coroutines.CancellationException
import javax.inject.Inject

class AllDebridCloudLibraryProviderApi internal constructor(
    private val client: AllDebridClient,
) : CloudLibraryProviderApi {
    @Inject constructor(service: AllDebridService) : this(service.client)

    override val provider = DebridProviders.AllDebrid

    override suspend fun listItems(apiKey: String): Result<List<CloudLibraryItem>> = try {
        val magnets = client.accountMagnets(apiKey)
        val files = client.accountFiles(apiKey, magnets.filter { it.ready }.map { it.id })
        val items = magnets.map { magnet ->
            val children = files[magnet.id].orEmpty()
                .groupBy { it.path }.values.mapNotNull { it.singleOrNull() }
                .map { file ->
                    CloudLibraryFile(
                        id = file.path, name = file.path, sizeBytes = file.size,
                        playable = file.link.isNotBlank() && file.path.hasDebridVideoExtension(),
                    )
                }.sortedWith(compareBy<CloudLibraryFile> { !it.playable }.thenBy { it.name.lowercase() })
            CloudLibraryItem(
                providerId = provider.id, providerName = provider.displayName,
                id = magnet.id, type = CloudLibraryItemType.Torrent, name = magnet.name,
                status = magnet.status, sizeBytes = magnet.size,
                progressFraction = if (magnet.ready) 1f else
                    magnet.size?.takeIf { it > 0 }?.let { size ->
                        magnet.downloaded?.let { (it.toDouble() / size).coerceIn(0.0, 1.0).toFloat() }
                    },
                files = children,
            )
        }
        // Only unique metadata IDs are shown; a collision must never play the wrong saved link.
        val saved = client.savedLinks(apiKey).groupBy { it.identity }.values.mapNotNull { group ->
            val entry = group.singleOrNull() ?: return@mapNotNull null
            CloudLibraryItem(
                providerId = provider.id, providerName = provider.displayName,
                id = entry.identity, type = CloudLibraryItemType.WebDownload, name = entry.name,
                sizeBytes = entry.size, status = "Ready",
                files = listOf(CloudLibraryFile(
                    id = entry.identity, name = entry.name, sizeBytes = entry.size,
                    playable = entry.name.hasDebridVideoExtension(),
                )),
            )
        }
        Result.success((items + saved).sortedBy { it.name.lowercase() })
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        Result.failure(IllegalStateException("AllDebrid"))
    }

    override suspend fun resolvePlayback(
        apiKey: String, item: CloudLibraryItem, file: CloudLibraryFile,
    ): CloudLibraryPlaybackResult {
        if (item.providerId != provider.id || !file.playable) return CloudLibraryPlaybackResult.NotPlayable
        return try {
            // Look up the exact file using current credentials. Never keep protected URLs in UI state.
            val selected = when (item.type) {
                CloudLibraryItemType.Torrent -> {
                    val id = item.id.takeIf { it.toLongOrNull()?.let { value -> value > 0 } == true }
                        ?: return CloudLibraryPlaybackResult.NotPlayable
                    client.accountFiles(apiKey, listOf(id))[id].orEmpty()
                        .singleOrNull { it.path == file.id && it.path.hasDebridVideoExtension() && it.link.isNotBlank() }
                }
                CloudLibraryItemType.WebDownload -> {
                    if (file.id != item.id) return CloudLibraryPlaybackResult.NotPlayable
                    client.savedLinks(apiKey).singleOrNull { it.identity == item.id && it.name.hasDebridVideoExtension() }
                        ?.let { AllDebridFile(it.name, it.size, it.link) }
                }
                else -> null
            } ?: return CloudLibraryPlaybackResult.NotPlayable
            val link = client.unlock(apiKey, selected)
            CloudLibraryPlaybackResult.Success(
                url = link.url, filename = link.filename ?: selected.path.substringAfterLast('/'),
                videoSizeBytes = link.size ?: selected.size,
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            CloudLibraryPlaybackResult.Failed()
        }
    }
}
