package com.kovelyx.cloud.catalogues

import kotlinx.serialization.json.*

/** Ordered fingerprints of the last local projection. Never persist URLs, artwork or sources here. */
internal class CatalogueChanges(private val digest: (ByteArray) -> String) {
    private fun hash(text: String) = digest(text.encodeToByteArray()).take(32)
    private fun folders(row: JsonObject) = row["folders"]?.jsonArray ?: JsonArray(emptyList())
    private fun index(rows: JsonArray): Map<String, JsonObject> = rows.map { it.jsonObject }
        .associateBy { hash(it.getValue("id").jsonPrimitive.content) }
        .also { require(it.size == rows.size) { "Identifiants de catalogue dupliqués" } }

    fun checkpoint(local: String): Map<String, String> = buildMap {
        for ((id, row) in index(Json.parseToJsonElement(local).jsonArray)) {
            put(id, hash(JsonObject(row - "folders").toString()))
            for ((child, folder) in index(folders(row))) put("$id/$child", hash(folder.toString()))
        }
    }

    /** Apply only offline edits over a newer cloud revision. A local edit wins a same-folder tie. */
    fun merge(base: Map<String, String>, local: String, cloud: String): String {
        val original = base.keys.groupBy { it.substringBeforeLast('/', "") }
        fun combine(parent: String, left: JsonArray, right: JsonArray): JsonArray {
            val before = original[parent].orEmpty().map { it.substringAfterLast('/') }
            val ours = index(left)
            val theirs = index(right)
            val prefix = if (parent.isEmpty()) "" else "$parent/"
            // Keep cloud order unless the user inserted or moved an item locally.
            val order = if (ours.keys.toList() == before.filter { it in ours })
                theirs.keys + ours.keys else ours.keys + theirs.keys
            return JsonArray(order.mapNotNull { id ->
                val key = prefix + id
                val previous = base[key]
                val mine = ours[id] ?: return@mapNotNull if (previous == null) theirs[id] else null
                val other = theirs[id]
                if (parent.isNotEmpty()) return@mapNotNull if (hash(mine.toString()) == previous) other else mine
                val unchanged = hash(JsonObject(mine - "folders").toString()) == previous
                if (other == null) {
                    if (unchanged && index(folders(mine)).map { (child, row) -> "$id/$child" to hash(row.toString()) } ==
                        original[id].orEmpty().map { it to base[it] }) return@mapNotNull null
                    return@mapNotNull mine
                }
                val merged = combine(id, folders(mine), folders(other))
                JsonObject((if (unchanged) other else mine) + ("folders" to merged))
            })
        }
        return combine("", Json.parseToJsonElement(local).jsonArray, Json.parseToJsonElement(cloud).jsonArray).toString()
    }
}
