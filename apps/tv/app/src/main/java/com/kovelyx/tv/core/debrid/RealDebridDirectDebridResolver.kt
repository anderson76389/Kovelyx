package com.kovelyx.tv.core.debrid

import com.kovelyx.tv.data.local.DebridSettingsDataStore
import com.kovelyx.tv.data.remote.api.RealDebridApi
import com.kovelyx.tv.data.remote.dto.RealDebridTorrentInfoDto
import com.kovelyx.tv.domain.model.Stream
import com.kovelyx.tv.domain.model.StreamClientResolve
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
class RealDebridDirectDebridResolver @Inject constructor(
    private val dataStore: DebridSettingsDataStore,
    private val api: RealDebridApi,
    private val fileSelector: RealDebridFileSelector
) {
    suspend fun resolve(
        stream: Stream,
        season: Int?,
        episode: Int?
    ): DirectDebridResolveResult {
        val resolve = stream.clientResolve ?: return DirectDebridResolveResult.Error
        val apiKey = dataStore.settings.first().realDebridApiKey.trim()
        if (apiKey.isBlank()) return DirectDebridResolveResult.MissingApiKey
        val magnet = DebridMagnetBuilder.fromResolve(resolve)
            ?: return DirectDebridResolveResult.Stale
        val authorization = "Bearer $apiKey"

        return try {
            val add = api.addMagnet(authorization, magnet)
            val torrentId = add.body()?.id?.takeIf { add.isSuccessful && it.isNotBlank() }
                ?: return add.toFailureForAdd()
            var resolved = false
            try {
                val infoBefore = settledInfo(authorization, torrentId, setOf("magnet_conversion"))
                if (!infoBefore.isSuccessful) return DirectDebridResolveResult.Stale
                val file = fileSelector.selectFile(
                    files = infoBefore.body()?.files.orEmpty(),
                    resolve = resolve,
                    season = season,
                    episode = episode
                ) ?: return DirectDebridResolveResult.Stale
                val fileId = file.id ?: return DirectDebridResolveResult.Stale
                val select = api.selectFiles(
                    authorization = authorization,
                    id = torrentId,
                    files = fileId.toString()
                )
                if (!select.isSuccessful && select.code() != 202) {
                    return DirectDebridResolveResult.Stale
                }

                val infoAfter = settledInfo(authorization, torrentId, SETTLING_STATUSES)
                if (!infoAfter.isSuccessful) return DirectDebridResolveResult.Stale
                if (infoAfter.body()?.status?.lowercase() in DOWNLOADING_STATUSES) {
                    return DirectDebridResolveResult.NotCached
                }
                val link = infoAfter.body()?.firstDownloadLink()
                    ?: return DirectDebridResolveResult.Stale
                val unrestrict = api.unrestrictLink(authorization, link)
                if (!unrestrict.isSuccessful) return DirectDebridResolveResult.Stale
                val url = unrestrict.body()?.download?.takeIf { it.isNotBlank() }
                    ?: return DirectDebridResolveResult.Stale
                resolved = true
                DirectDebridResolveResult.Success(
                    url = url,
                    filename = unrestrict.body()?.filename?.takeIf { it.isNotBlank() }
                        ?: file.displayName().takeIf { it.isNotBlank() },
                    videoSize = unrestrict.body()?.filesize ?: file.bytes
                )
            } finally {
                if (!resolved) {
                    // Also when playback was cancelled, otherwise the torrent stays in the account.
                    withContext(NonCancellable) {
                        runCatching { api.deleteTorrent(authorization, torrentId) }
                    }
                }
            }
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            DirectDebridResolveResult.Error
        }
    }

    /** Real-Debrid converts the magnet and prepares cached files asynchronously: allow it a few seconds. */
    private suspend fun settledInfo(
        authorization: String,
        torrentId: String,
        pendingStatuses: Set<String>
    ): retrofit2.Response<RealDebridTorrentInfoDto> {
        var info = api.getTorrentInfo(authorization, torrentId)
        repeat(INFO_ATTEMPTS - 1) {
            if (info.body()?.status?.lowercase() !in pendingStatuses) return info
            delay(INFO_DELAY_MS)
            info = api.getTorrentInfo(authorization, torrentId)
        }
        return info
    }

    private companion object {
        const val INFO_ATTEMPTS = 5
        const val INFO_DELAY_MS = 700L
        val SETTLING_STATUSES = setOf("waiting_files_selection", "queued", "compressing", "uploading")
        val DOWNLOADING_STATUSES = setOf("queued", "downloading", "compressing", "uploading")
    }

    private fun retrofit2.Response<com.kovelyx.tv.data.remote.dto.RealDebridAddTorrentDto>.toFailureForAdd(): DirectDebridResolveResult {
        return when (code()) {
            401, 403 -> DirectDebridResolveResult.Error
            else -> DirectDebridResolveResult.Stale
        }
    }

    private fun RealDebridTorrentInfoDto.firstDownloadLink(): String? {
        if (!status.equals("downloaded", ignoreCase = true)) return null
        return links.orEmpty().firstOrNull { it.isNotBlank() }
    }
}
