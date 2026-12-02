package com.kovelyx.cloud.addons

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.Json

@Serializable
data class CloudAddon(val url: String, val name: String = "", val enabled: Boolean = true)
@Serializable
private data class AddonCheckpoint(val items: List<CloudAddon>, val pending: Boolean = false, val initialized: Boolean = true, val revision: Int = 0)
data class CloudAddonRow(val revision: Int, val items: List<CloudAddon>, val defaultsVersion: Int = 0)

/** One revisioned ordered list per owned profile. Empty lists carry removals too. */
class CloudAddonEngine(private val load: (String) -> String?, private val save: (String, String) -> Unit, private val policy: AddonDefaultsPolicy? = null) {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    fun edited(key: String, items: List<CloudAddon>) {
        val previous = load(key)?.let { json.decodeFromString<AddonCheckpoint>(it) }
        save(key, json.encodeToString(previous?.copy(pending = true) ?: AddonCheckpoint(items, true, false)))
    }
    suspend fun synchronize(key: String, local: List<CloudAddon>, remote: CloudAddonRow?,
        write: suspend (List<CloudAddon>, Int) -> Unit,
        apply: suspend (List<CloudAddon>) -> Boolean): Boolean {
        require(local.size <= 100) { "100 extensions maximum pour la synchronisation" }
        require(local.all { (it.url.startsWith("https://") || it.url.startsWith("http://")) && it.url.length <= 24_000 && it.name.length <= 500 })
        val previous = load(key)?.let { json.decodeFromString<AddonCheckpoint>(it) }
        val remoteRevision = remote?.revision ?: 0
        // A broad sync may have captured its rows before an independent addon push.
        // Never apply an older list over a newer acknowledged edit.
        check(remoteRevision >= (previous?.revision ?: 0)) { "Révision des extensions périmée ; nouvelle lecture nécessaire" }
        val dirty = previous?.let { it.pending || it.items != local } ?: (remote == null)
        val initialized = previous?.initialized == true || (previous != null && remote != null && previous.items == remote.items)
        val initial = if (dirty && !initialized && remote != null) {
            // First device import preserves configured providers already present on another device.
            (local + remote.items).distinctBy { canonicalAddonManifestUrl(it.url) }
        } else if (dirty && previous != null && initialized && remote != null && previous.items != local) {
            mergeAddonChanges(previous.items, local, remote.items)
        } else if (dirty) local else remote?.items ?: local
        val needsDefaults = policy != null && (remote?.defaultsVersion ?: 0) < ADDON_DEFAULTS_VERSION
        val selected = when {
            needsDefaults -> policy!!.seed(initial)
            policy != null -> policy.clean(initial)
            else -> initial
        }
        require(selected.size <= 100)
        require(selected.all { (it.url.startsWith("https://") || it.url.startsWith("http://")) && it.url.length <= 24_000 && it.name.length <= 500 })
        val rewrite = remote == null || needsDefaults || (dirty || selected != initial) && selected != remote.items
        if (rewrite) {
            // A remote migration must be durable locally before publication. If its
            // HTTP response is lost, retrying cannot replace remote addons with an old local list.
            if (selected != local && !apply(selected)) return false
            save(key, json.encodeToString(AddonCheckpoint(selected, true, initialized, remoteRevision)))
            write(selected, remote?.revision ?: 0)
        }
        // A profile/account switch or edit during HTTP must not be overwritten or acknowledged.
        if (!apply(selected)) return false
        save(key, json.encodeToString(AddonCheckpoint(selected, revision = remoteRevision + if (rewrite) 1 else 0)))
        return true
    }
}

/** Three-way merge: retain other devices' changes unless this device explicitly changed the same addon. */
internal fun mergeAddonChanges(base: List<CloudAddon>, local: List<CloudAddon>, remote: List<CloudAddon>): List<CloudAddon> {
    fun key(item: CloudAddon) = canonicalAddonManifestUrl(item.url)
    val before = base.associateBy(::key)
    val here = local.associateBy(::key)
    val there = remote.associateBy(::key)
    val keys = (before.keys + here.keys + there.keys)
    val merged = keys.mapNotNull { id ->
        val old = before[id]
        val changed = here[id]
        val latest = there[id]
        val result = if (changed != old) {
            if (changed != null && old != null && latest != null) changed.copy(
                name = if (changed.name != old.name) changed.name else latest.name,
                enabled = if (changed.enabled != old.enabled) changed.enabled else latest.enabled,
            ) else changed
        } else latest
        result?.let { id to it }
    }.toMap()
    // Preserve remote ordering when this device only changed a name/flag.
    val commonLocal = local.map(::key).filter { it in before }
    val commonBase = base.map(::key).filter { it in here }
    val localStructureChanged = commonLocal != commonBase || here.keys != before.keys
    val preferred = if (localStructureChanged) local.map(::key) + remote.map(::key)
        else remote.map(::key) + local.map(::key)
    return preferred.distinct().mapNotNull { merged[it] }
}
