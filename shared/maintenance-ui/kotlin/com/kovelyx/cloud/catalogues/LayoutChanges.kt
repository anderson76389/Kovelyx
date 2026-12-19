package com.kovelyx.cloud.catalogues

import kotlinx.serialization.json.*

/** Compare the device's last projection, including the order, without storing titles or source IDs. */
internal class LayoutChanges(private val digest: (ByteArray) -> String) {
    private fun hash(value: String) = digest(value.encodeToByteArray()).take(32)
    private fun index(layout: JsonObject): Map<String, JsonObject> =
        layout["items"]?.jsonArray.orEmpty().map { it.jsonObject }.associateBy { row ->
            val key = row["key"]?.jsonPrimitive?.content.orEmpty()
            val id = row["collection_id"]?.jsonPrimitive?.content.orEmpty()
            val identity = when {
                row["is_collection"]?.jsonPrimitive?.booleanOrNull == true -> "collection_$id"
                key.startsWith("collection_") -> key
                else -> listOf("addon_id", "type", "catalog_id").map { row[it]?.jsonPrimitive?.content.orEmpty() }
                    .let { if (it.all(String::isEmpty)) key else JsonArray(it.map(::JsonPrimitive)).toString() }
            }
            hash(identity)
        }

    private val rootFields = listOf("show_catalog_type", "hide_unreleased_content")
    private val rowFields = listOf("enabled", "custom_title")

    fun checkpoint(local: String): Map<String, String> = buildMap {
        val layout = Json.parseToJsonElement(local).jsonObject
        for (field in rootFields) layout[field]?.let { put(field, hash(it.toString())) }
        for ((key, row) in index(layout)) {
            put(key, "")
            for (field in rowFields) row[field]?.let { put("$key/$field", hash(it.toString())) }
        }
    }

    /** Keep remote-only fields and rows. Only an explicit local reorder overrides the remote order. */
    fun merge(base: Map<String, String>, local: String, cloud: String): String {
        val left = Json.parseToJsonElement(local).jsonObject
        val right = Json.parseToJsonElement(cloud).jsonObject
        val ours = index(left)
        val theirs = index(right)
        val previous = base.keys.filter { '/' !in it && it !in rootFields && it in ours }
        val reordered = ours.keys.filter { it in base } != previous
        val order = if (reordered) ours.keys + theirs.keys else theirs.keys + ours.keys
        fun changed(name: String, value: JsonElement) = hash(value.toString()) != base[name]
        val rows = order.mapNotNull { key ->
            val mine = ours[key] ?: return@mapNotNull theirs[key]
            val other = theirs[key] ?: return@mapNotNull mine.takeIf { key !in base }
            JsonObject(other + mine.filter { (field, value) ->
                field in rowFields && changed("$key/$field", value)
            })
        }.mapIndexed { position, row -> JsonObject(row + ("order" to JsonPrimitive(position))) }
        return JsonObject(right + left.filter { (field, value) ->
            field in rootFields && changed(field, value)
        } + ("items" to JsonArray(rows))).toString()
    }
}
