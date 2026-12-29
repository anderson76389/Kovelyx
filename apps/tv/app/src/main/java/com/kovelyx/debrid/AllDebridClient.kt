package com.kovelyx.debrid

import kotlinx.coroutines.delay
import kotlinx.serialization.json.*

/** Large season packs and accounts exceed the default 1 MiB limit of the app's HTTP helper. */
const val ALL_DEBRID_MAX_RESPONSE_BYTES = 16 * 1024 * 1024

data class DebridHttpReply(val status: Int, val body: String)
fun interface AllDebridTransport {
    suspend fun request(endpoint: String, apiKey: String, fields: List<Pair<String, String>>): DebridHttpReply
}
data class AllDebridFile(val path: String, val size: Long, val link: String)
data class AllDebridLink(val url: String, val filename: String?, val size: Long?)
data class AllDebridAccountMagnet(
    val id: String, val name: String, val status: String?, val ready: Boolean,
    val size: Long?, val downloaded: Long?,
)
data class AllDebridSavedLink(
    val name: String, val size: Long, val date: Long, val host: String, val link: String,
) {
    // Metadata only: never place the original protected URL in a library ID.
    val identity: String get() = "$date:$size:${host.length}:$host:$name"
}

/** Direct official API; credentials never go through an application backend. */
class AllDebridClient(private val transport: AllDebridTransport) {
    private suspend fun call(endpoint: String, key: String, fields: List<Pair<String, String>> = emptyList()): JsonObject {
        require(key.isNotBlank()) { "Missing AllDebrid key" }
        val reply = transport.request(endpoint, key.trim(), fields)
        require(reply.body.length <= ALL_DEBRID_MAX_RESPONSE_BYTES) { "AllDebrid response too large" }
        val root = Json.parseToJsonElement(reply.body).jsonObject
        if (reply.status !in 200..299 || root["status"]?.jsonPrimitive?.content != "success") {
            val code = ((root["error"] as? JsonObject)?.get("code") as? JsonPrimitive)?.contentOrNull.orEmpty()
            throw DebridServiceException(reply.status, code.take(80))
        }
        return root["data"]?.jsonObject ?: error("Missing AllDebrid response data")
    }
    suspend fun validate(key: String): Boolean = call("user", key)["user"] is JsonObject
    /** Existing account contents only: no upload, deletion or polling. */
    suspend fun accountMagnets(key: String): List<AllDebridAccountMagnet> =
        call("magnet/status", key)["magnets"]?.jsonArray?.mapNotNull { element ->
            val item = element.jsonObject
            val id = item["id"]?.jsonPrimitive?.contentOrNull
                ?.takeIf { it.toLongOrNull()?.let { value -> value > 0 } == true } ?: return@mapNotNull null
            val name = item["filename"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            AllDebridAccountMagnet(
                id, name, item["status"]?.jsonPrimitive?.contentOrNull,
                item["statusCode"]?.jsonPrimitive?.intOrNull == 4,
                item["size"]?.jsonPrimitive?.longOrNull,
                item["downloaded"]?.jsonPrimitive?.longOrNull,
            )
        }?.distinctBy { it.id } ?: error("Missing AllDebrid account magnets")

    /** Request files in small batches and ignore invalid/expired individual IDs. */
    suspend fun accountFiles(key: String, ids: List<String>): Map<String, List<AllDebridFile>> {
        require(ids.all { it.toLongOrNull()?.let { value -> value > 0 } == true })
        val result = mutableMapOf<String, List<AllDebridFile>>()
        for (batch in ids.distinct().chunked(10)) {
            val magnets = call("magnet/files", key, batch.map { "id[]" to it })["magnets"]?.jsonArray
                ?: error("Missing AllDebrid account files")
            for (element in magnets) {
                val item = element.jsonObject
                val id = item["id"]?.jsonPrimitive?.contentOrNull ?: continue
                if (id !in batch || item["error"] != null) continue
                val files = item["files"] as? JsonArray ?: continue
                result[id] = flattenAllDebridFiles(files)
            }
        }
        return result
    }

    suspend fun savedLinks(key: String): List<AllDebridSavedLink> =
        call("user/links", key)["links"]?.jsonArray?.mapNotNull { element ->
            val item = element.jsonObject
            val name = item["filename"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            val link = item["link"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            AllDebridSavedLink(
                name, item["size"]?.jsonPrimitive?.longOrNull ?: 0,
                item["date"]?.jsonPrimitive?.longOrNull ?: 0,
                item["host"]?.jsonPrimitive?.contentOrNull.orEmpty(), link,
            )
        } ?: error("Missing AllDebrid saved links")

    suspend fun files(key: String, magnet: String): List<AllDebridFile> {
        val uploaded = call("magnet/upload", key, listOf("magnets[]" to magnet))["magnets"]?.jsonArray?.singleOrNull()?.jsonObject
            ?: error("Missing AllDebrid magnet")
        check(uploaded["error"] == null) { "AllDebrid rejected the magnet" }
        if (uploaded["ready"]?.jsonPrimitive?.booleanOrNull != true) return emptyList()
        val id = uploaded["id"]?.jsonPrimitive?.content ?: error("Missing AllDebrid magnet ID")
        val item = call("magnet/files", key, listOf("id[]" to id))["magnets"]?.jsonArray
            ?.map { it.jsonObject }?.firstOrNull { it["id"]?.jsonPrimitive?.content == id }
            ?: error("Missing AllDebrid files")
        check(item["error"] == null) { "AllDebrid files unavailable" }
        return flattenAllDebridFiles(item["files"]?.jsonArray ?: JsonArray(emptyList()))
    }
    suspend fun unlock(key: String, file: AllDebridFile): AllDebridLink {
        val data = call("link/unlock", key, listOf("link" to file.link))
        val link = data["link"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
            ?: delayedLink(key, data["delayed"]?.jsonPrimitive?.contentOrNull).orEmpty()
        check(link.startsWith("https://") || link.startsWith("http://")) { "AllDebrid link not ready" }
        return AllDebridLink(link, data["filename"]?.jsonPrimitive?.content,
            data["filesize"]?.jsonPrimitive?.longOrNull)
    }

    /** Some hosts need a few seconds; the official API asks for at least 5 seconds between checks. */
    private suspend fun delayedLink(key: String, id: String?): String? {
        if (id == null || id.toLongOrNull() == null) return null
        repeat(3) {
            delay(5_000)
            val data = call("link/delayed", key, listOf("id" to id))
            when (data["status"]?.jsonPrimitive?.intOrNull) {
                2 -> return data["link"]?.jsonPrimitive?.contentOrNull
                1 -> Unit
                else -> return null
            }
        }
        return null
    }
}

fun flattenAllDebridFiles(files: JsonArray): List<AllDebridFile> = buildList {
    fun walk(items: JsonArray, prefix: String, depth: Int) {
        require(depth <= 32 && size <= 10000) { "AllDebrid file tree too large" }
        for (element in items) {
            val item = element.jsonObject
            val name = item["n"]?.jsonPrimitive?.content.orEmpty()
            val path = if (prefix.isEmpty()) name else "$prefix/$name"
            val children = item["e"] as? JsonArray
            if (children != null) walk(children, path, depth + 1)
            else {
                require(size < 10000) { "Too many AllDebrid files" }
                add(AllDebridFile(path, item["s"]?.jsonPrimitive?.longOrNull ?: 0,
                    item["l"]?.jsonPrimitive?.content.orEmpty()))
            }
        }
    }
    walk(files, "", 0)
}
