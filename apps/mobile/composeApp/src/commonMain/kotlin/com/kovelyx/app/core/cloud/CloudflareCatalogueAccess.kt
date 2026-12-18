package com.kovelyx.app.core.cloud

import com.kovelyx.app.core.auth.AuthRepository
import com.kovelyx.app.core.auth.AuthState
import com.kovelyx.app.features.profiles.ProfileRepository
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*

/** Only catalogue access, in memory, scoped to the verified account and active profile. */
internal object CloudflareCatalogueAccess {
    internal class Target(val session: CloudflareAccountClient.Session, val profile: Int, val uuid: String)
    private class Entry(val target: Target, val version: Int, val tmdb: String, val trakt: String, val locked: Boolean = false)
    private val lock = Mutex()
    private val state = MutableStateFlow<Entry?>(null)
    private val changes = MutableStateFlow(0)
    val revision = changes.asStateFlow()

    fun target(): Target? {
        val session = CloudflareAccountClient.currentSession ?: return null
        val auth = AuthRepository.state.value as? AuthState.Authenticated ?: return null
        if (auth.isAnonymous || auth.userId != session.userId) return null
        val profile = ProfileRepository.activeProfileId
        val uuid = ProfileRepository.state.value.profiles.firstOrNull { it.profileIndex == profile }?.id ?: return null
        if (!uuid.matches(Regex("[a-fA-F0-9-]{36}"))) return null
        return Target(session, profile, uuid)
    }

    private fun same(a: Target, b: Target?): Boolean =
        b != null && a.session == b.session && a.profile == b.profile && a.uuid == b.uuid
    private fun active(): Entry? = state.value?.takeIf { same(it.target, target()) }
    fun tmdbKey(): String = active()?.tmdb.orEmpty()
    // Only first-party TMDB calls may use this override. Plugin runtimes keep
    // using the separate local setting, never a private cloud credential.
    fun pinnedTmdbKey(): String = active()?.takeIf { it.locked }?.tmdb.orEmpty()
    fun traktClientId(): String = active()?.trakt.orEmpty()
    fun isShared(): Boolean = active()?.let { it.tmdb.isNotBlank() || it.trakt.isNotBlank() } ?: false

    private fun update(entry: Entry?) {
        val old = state.value
        if (old == null && entry == null) return
        if (old != null && entry != null && same(old.target, entry.target) &&
            old.version == entry.version && old.tmdb == entry.tmdb && old.trakt == entry.trakt && old.locked == entry.locked) return
        state.value = entry
        changes.value += 1
    }

    suspend fun synchronize(profile: Int, uuid: String, rows: List<JsonObject>) = lock.withLock {
        val target = target() ?: return@withLock
        if (target.profile != profile || target.uuid != uuid) return@withLock
        if (state.value != null && active() == null) update(null)
        val row = rows.firstOrNull { it["category"]?.jsonPrimitive?.content == "profile_settings" &&
            it["itemKey"]?.jsonPrimitive?.content == "catalogue_access_v1" }
        val version = row?.get("revision")?.jsonPrimitive?.intOrNull ?: 0
        if (active()?.version == version) return@withLock
        if (row == null || row["deleted"]?.jsonPrimitive?.booleanOrNull == true) {
            update(Entry(target, version, "", ""))
            return@withLock
        }
        val value = CloudflareAccountClient.readCatalogueAccess(uuid)
        if (!same(target, target())) return@withLock
        check(value["schema"]?.jsonPrimitive?.intOrNull == 1)
        val receivedVersion = value["revision"]?.jsonPrimitive?.intOrNull ?: error("Version absente")
        val present = value["present"]?.jsonPrimitive?.booleanOrNull == true
        val tmdb = if (present) value["tmdbKey"]?.jsonPrimitive?.content.orEmpty() else ""
        val trakt = if (present) value["traktClientId"]?.jsonPrimitive?.content.orEmpty() else ""
        check((tmdb.isEmpty() || tmdb.matches(Regex("[a-fA-F0-9]{32}"))) &&
            (trakt.isEmpty() || trakt.matches(Regex("[a-fA-F0-9]{64}"))))
        update(Entry(target, receivedVersion, tmdb, trakt, value["tmdbLocked"]?.jsonPrimitive?.booleanOrNull == true))
    }

    suspend fun publish(expected: Target, tmdb: String, trakt: String) = lock.withLock {
        check(same(expected, target())) { "Profil modifié" }
        require(tmdb.isNotBlank() || trakt.isNotBlank()) { "Aucun accès à partager" }
        val previous = CloudflareAccountClient.readCatalogueAccess(expected.uuid, statusOnly = true)
        val version = previous["revision"]?.jsonPrimitive?.intOrNull ?: error("Version absente")
        check(same(expected, target())) { "Profil modifié" }
        val result = CloudflareAccountClient.writeCatalogueAccess(expected.uuid, version, tmdb, trakt)
        check(same(expected, target())) { "Profil modifié" }
        update(Entry(expected, result["revision"]?.jsonPrimitive?.intOrNull ?: error("Version absente"), tmdb, trakt, result["tmdbLocked"]?.jsonPrimitive?.booleanOrNull == true))
        CloudflareDataSync.request(expected.profile)
    }

    suspend fun revoke(expected: Target) = lock.withLock {
        check(same(expected, target())) { "Profil modifié" }
        val previous = CloudflareAccountClient.readCatalogueAccess(expected.uuid, statusOnly = true)
        val version = previous["revision"]?.jsonPrimitive?.intOrNull ?: error("Version absente")
        check(same(expected, target())) { "Profil modifié" }
        val result = CloudflareAccountClient.removeCatalogueAccess(expected.uuid, version)
        check(same(expected, target())) { "Profil modifié" }
        update(Entry(expected, result["revision"]?.jsonPrimitive?.intOrNull ?: error("Version absente"), "", ""))
        CloudflareDataSync.request(expected.profile)
    }
}
