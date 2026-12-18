package com.kovelyx.tv.core.sync

import com.kovelyx.tv.core.auth.CloudflareTvAccountClient
import com.kovelyx.tv.core.profile.ProfileManager
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject

/** Shared catalogue keys never become OAuth credentials or persistent TV settings. */
internal object CloudflareTvCatalogueAccess {
    private class Entry(
        val account: CloudflareTvAccountClient.Account, val manager: ProfileManager,
        val profile: Int, val uuid: String, val version: Int, val tmdb: String, val trakt: String, val locked: Boolean = false
    )
    private val lock = Mutex()
    private val state = MutableStateFlow<Entry?>(null)
    private val changes = MutableStateFlow(0)
    val revision = changes.asStateFlow()
    private fun matches(account: CloudflareTvAccountClient.Account, manager: ProfileManager, profile: Int, uuid: String) =
        CloudflareTvAccountClient.account == account && manager.activeProfileId.value == profile &&
            manager.profiles.value.singleOrNull { it.cloudProfileId == uuid }?.id == profile
    private fun active(): Entry? = state.value?.takeIf { matches(it.account, it.manager, it.profile, it.uuid) }
    fun tmdbKey(): String = active()?.tmdb.orEmpty()
    fun pinnedTmdbKey(): String = active()?.takeIf { it.locked }?.tmdb.orEmpty()
    fun traktClientId(): String = active()?.trakt.orEmpty()

    private fun update(entry: Entry?) {
        state.value = entry
        changes.value += 1
    }
    suspend fun synchronize(manager: ProfileManager, profile: Int, uuid: String, rows: List<JSONObject>) = lock.withLock {
        val account = CloudflareTvAccountClient.account ?: return@withLock
        if (!matches(account, manager, profile, uuid)) return@withLock
        if (state.value != null && active() == null) update(null)
        val row = rows.firstOrNull { it.optString("category") == "profile_settings" && it.optString("itemKey") == "catalogue_access_v1" }
        val version = row?.optInt("revision") ?: 0
        if (active()?.version == version) return@withLock
        if (row == null || row.optBoolean("deleted")) {
            update(Entry(account, manager, profile, uuid, version, "", ""))
            return@withLock
        }
        val value = CloudflareTvAccountClient.readCatalogueAccess(uuid)
        if (!matches(account, manager, profile, uuid)) return@withLock
        check(value.optInt("schema") == 1 && value.has("revision"))
        val present = value.optBoolean("present")
        val tmdb = if (present) value.optString("tmdbKey") else ""
        val trakt = if (present) value.optString("traktClientId") else ""
        check((tmdb.isEmpty() || tmdb.matches(Regex("[a-fA-F0-9]{32}"))) &&
            (trakt.isEmpty() || trakt.matches(Regex("[a-fA-F0-9]{64}"))))
        update(Entry(account, manager, profile, uuid, value.getInt("revision"), tmdb, trakt, value.optBoolean("tmdbLocked")))
    }
}
