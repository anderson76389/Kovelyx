package com.kovelyx.tv.core.cloud

import com.kovelyx.tv.core.debrid.DebridProviders
import com.kovelyx.tv.core.debrid.RealDebridCloudService
import com.kovelyx.tv.core.debrid.hasDebridVideoExtension
import com.kovelyx.debrid.RealDebridCloudClient
import com.kovelyx.debrid.RealDebridCloudTorrent
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException

@Singleton
class RealDebridCloudLibraryProviderApi internal constructor(
    private val client: RealDebridCloudClient,
) : CloudLibraryProviderApi {
    @Inject constructor(service: RealDebridCloudService) : this(service.client)

    override val provider = DebridProviders.RealDebrid

    // File names of finished torrents never change. Links are not kept.
    private var knownFiles: Map<String, List<CloudLibraryFile>> = emptyMap()

    override var hasPendingItems: Boolean = false
        private set

    override suspend fun listItems(apiKey: String): Result<List<CloudLibraryItem>> = try {
        val torrents = client.torrents(apiKey)
        val previous = knownFiles
        val missing = torrents
            .filter { it.ready && !it.isSingleVideo() && it.id !in previous }
            .take(MAX_DETAILS_PER_REFRESH)
        val loaded = client.files(apiKey, missing.map { it.id }).mapValues { (_, files) ->
            files.map { file ->
                CloudLibraryFile(
                    id = file.id, name = file.path, sizeBytes = file.size,
                    playable = file.path.hasDebridVideoExtension(),
                )
            }.sortedWith(compareBy<CloudLibraryFile> { !it.playable }.thenBy { it.name.lowercase() })
        }
        val ids = torrents.mapTo(mutableSetOf()) { it.id }
        val details = previous.filterKeys { it in ids } + loaded
        knownFiles = details
        hasPendingItems = torrents.any { it.ready && !it.isSingleVideo() && it.id !in details }
        Result.success(torrents.mapNotNull { torrent ->
            val files = when {
                !torrent.ready -> emptyList()
                torrent.isSingleVideo() ->
                    listOf(CloudLibraryFile(id = SINGLE_FILE_ID, name = torrent.name, sizeBytes = torrent.size))
                // Not read yet (rate limit): the next refresh adds it, rather than calling it unplayable.
                else -> details[torrent.id] ?: return@mapNotNull null
            }
            CloudLibraryItem(
                providerId = provider.id, providerName = provider.displayName,
                id = torrent.id, type = CloudLibraryItemType.Torrent, name = torrent.name,
                status = if (torrent.ready) "Ready" else torrent.status, sizeBytes = torrent.size,
                progressFraction = if (torrent.ready) 1f else torrent.progress,
                files = files,
            )
        }.sortedBy { it.name.lowercase() })
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        Result.failure(error)
    }

    override suspend fun resolvePlayback(
        apiKey: String, item: CloudLibraryItem, file: CloudLibraryFile,
    ): CloudLibraryPlaybackResult {
        if (item.providerId != provider.id || !file.playable) return CloudLibraryPlaybackResult.NotPlayable
        return try {
            val files = client.files(apiKey, item.id)
            val selected = (if (file.id == SINGLE_FILE_ID) files.singleOrNull() else files.singleOrNull { it.id == file.id })
                ?.takeIf { it.path.hasDebridVideoExtension() }
                ?: return CloudLibraryPlaybackResult.NotPlayable
            val link = client.unlock(apiKey, selected.link)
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

    private fun RealDebridCloudTorrent.isSingleVideo(): Boolean = links.size == 1 && name.hasDebridVideoExtension()

    private companion object {
        const val SINGLE_FILE_ID = "single"

        // Real-Debrid allows 250 requests a minute; leave room for playback.
        const val MAX_DETAILS_PER_REFRESH = 100
    }
}
