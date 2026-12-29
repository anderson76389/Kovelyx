package com.kovelyx.debrid

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.serialization.json.*

fun interface RealDebridTransport {
    suspend fun request(method: String, path: String, apiKey: String, fields: List<Pair<String, String>>): DebridHttpReply
}

data class RealDebridCloudFile(val id: String, val path: String, val size: Long, val link: String)
data class RealDebridCloudTorrent(
    val id: String, val name: String, val status: String, val size: Long?,
    val progress: Float?, val links: List<String>,
) {
    val ready: Boolean get() = status.equals("downloaded", ignoreCase = true)
}

/** Reads the torrents already in the account: never adds, selects or deletes anything. */
class RealDebridCloudClient(private val transport: RealDebridTransport) {
    private suspend fun call(
        method: String, path: String, key: String, fields: List<Pair<String, String>> = emptyList(),
    ): JsonElement? {
        require(key.isNotBlank()) { "Missing Real-Debrid key" }
        val reply = transport.request(method, path, key.trim(), fields)
        if (reply.status !in 200..299) {
            val code = runCatching {
                Json.parseToJsonElement(reply.body).jsonObject["error"]?.jsonPrimitive?.contentOrNull
            }.getOrNull().orEmpty()
            throw DebridServiceException(reply.status, code.take(80))
        }
        // An empty page is answered with 204 and no body.
        return reply.body.takeIf { it.isNotBlank() }?.let(Json::parseToJsonElement)
    }

    suspend fun torrents(key: String): List<RealDebridCloudTorrent> {
        val result = mutableListOf<RealDebridCloudTorrent>()
        for (page in 1..MAX_PAGES) {
            val entries = call("GET", "torrents?limit=$PAGE_SIZE&page=$page", key)?.jsonArray ?: break
            entries.mapNotNullTo(result) { element ->
                val item = element.jsonObject
                val id = item.text("id")?.takeIf { it.isSafeId() } ?: return@mapNotNullTo null
                RealDebridCloudTorrent(
                    id = id,
                    name = item.text("filename") ?: id,
                    status = item.text("status").orEmpty(),
                    size = (item["bytes"] as? JsonPrimitive)?.longOrNull,
                    progress = (item["progress"] as? JsonPrimitive)?.floatOrNull?.let { (it / 100f).coerceIn(0f, 1f) },
                    links = (item["links"] as? JsonArray).orEmpty().mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
                )
            }
            if (entries.size < PAGE_SIZE) break
        }
        return result.distinctBy { it.id }
    }

    suspend fun files(key: String, torrentId: String): List<RealDebridCloudFile> {
        require(torrentId.isSafeId()) { "Invalid Real-Debrid torrent ID" }
        val info = call("GET", "torrents/info/$torrentId", key)?.jsonObject ?: return emptyList()
        if (!info.text("status").equals("downloaded", ignoreCase = true)) return emptyList()
        val links = (info["links"] as? JsonArray).orEmpty().mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
        val selected = (info["files"] as? JsonArray).orEmpty().map { it.jsonObject }
            .filter { (it["selected"] as? JsonPrimitive)?.intOrNull == 1 }
        // Links follow the order of the selected files. Any other count means an archive: nothing to guess.
        if (links.size != selected.size) return emptyList()
        return selected.mapIndexedNotNull { index, file ->
            RealDebridCloudFile(
                id = file.text("id") ?: return@mapIndexedNotNull null,
                path = file.text("path")?.removePrefix("/") ?: return@mapIndexedNotNull null,
                size = (file["bytes"] as? JsonPrimitive)?.longOrNull ?: 0,
                link = links[index],
            )
        }
    }

    /** Files of several torrents, a few requests at a time. A failed torrent is absent from the result. */
    suspend fun files(key: String, torrentIds: List<String>): Map<String, List<RealDebridCloudFile>> {
        val result = mutableMapOf<String, List<RealDebridCloudFile>>()
        for (batch in torrentIds.chunked(PARALLEL_REQUESTS)) {
            val loaded = coroutineScope {
                batch.map { id ->
                    async {
                        try {
                            id to files(key, id)
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (_: Exception) {
                            null
                        }
                    }
                }.awaitAll()
            }
            loaded.filterNotNull().toMap(result)
            // Most likely the rate limit: stop here, the next refresh continues.
            if (loaded.all { it == null }) break
        }
        return result
    }

    suspend fun unlock(key: String, link: String): AllDebridLink {
        val data = call("POST", "unrestrict/link", key, listOf("link" to link))?.jsonObject
            ?: error("Missing Real-Debrid link")
        val url = data.text("download").orEmpty()
        check(url.startsWith("https://") || url.startsWith("http://")) { "Real-Debrid link not ready" }
        return AllDebridLink(url, data.text("filename"), (data["filesize"] as? JsonPrimitive)?.longOrNull)
    }

    private fun JsonObject.text(name: String): String? =
        (this[name] as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }

    private fun String.isSafeId(): Boolean = isNotEmpty() && all { it.isLetterOrDigit() }

    private companion object {
        const val PAGE_SIZE = 100
        const val MAX_PAGES = 20
        const val PARALLEL_REQUESTS = 5
    }
}
