package com.kovelyx.tv.core.sync

import android.content.Context
import com.kovelyx.cloud.addons.CloudAddon
import com.kovelyx.cloud.addons.AddonDefaultsPolicy
import com.kovelyx.cloud.addons.ADDON_DEFAULTS_VERSION
import com.kovelyx.cloud.addons.CloudAddonEngine
import com.kovelyx.cloud.addons.CloudAddonRow
import com.kovelyx.tv.core.auth.CloudflareTvAccountClient
import com.kovelyx.tv.core.profile.ProfileManager
import com.kovelyx.tv.data.local.AddonPreferences
import dagger.hilt.android.qualifiers.ApplicationContext
import java.security.MessageDigest
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.json.JSONObject

@Singleton
class AddonSyncService @Inject constructor(
    private val addonPreferences: AddonPreferences,
    private val profileManager: ProfileManager,
    @ApplicationContext context: Context
) {
    private val cloudMutex = Mutex()
    private val localOutboxLock = Any()
    private val cloudJson = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val cloudStore = context.getSharedPreferences("kovelyx_cloud_addons", Context.MODE_PRIVATE)
    private val cloudEngine = CloudAddonEngine({ key -> cloudStore.getString(key, null) },
        { key, value -> cloudStore.edit().putString(key, value).apply() },
        AddonDefaultsPolicy { value -> MessageDigest.getInstance("SHA-256").digest(value.toByteArray()).joinToString("") { "%02x".format(it.toInt() and 255) } })

    suspend fun markLocalAddonsChanged() {
        val owner = CloudflareTvAccountClient.account?.id ?: return
        val activeId = profileManager.activeProfileId.value
        val effectiveId = if (profileManager.activeProfile?.usesPrimaryAddons == true) 1 else activeId
        val profile = profileManager.profiles.value.singleOrNull { it.id == effectiveId } ?: return
        // The snapshot call also makes local default migration durable before a queued push.
        addonPreferences.cloudSnapshot(effectiveId)
        if (CloudflareTvAccountClient.account?.id != owner || profileManager.activeProfileId.value != activeId ||
            profileManager.profiles.value.singleOrNull { it.id == effectiveId }?.cloudProfileId != profile.cloudProfileId) return
        synchronized(localOutboxLock) {
            val token = java.util.UUID.randomUUID().toString()
            val marker = profile.cloudProfileId?.let { "$it:$token" } ?: token
            cloudStore.edit().putString("$owner.local-addon-edit.$effectiveId", marker).apply()
        }
    }

    suspend fun synchronizeCloudAddons(
        knownProfileId: String? = null,
        knownRows: List<JSONObject>? = null,
        expectedActiveId: Int = profileManager.activeProfileId.value,
        expectedOwner: String? = CloudflareTvAccountClient.account?.id,
    ): Unit = cloudMutex.withLock {
        val account = CloudflareTvAccountClient.account ?: error("Compte Kovelyx non connecté")
        val activeId = profileManager.activeProfileId.value
        check(activeId == expectedActiveId && account.id == expectedOwner) { "Compte ou profil modifié" }
        val effectiveId = if (profileManager.activeProfile?.usesPrimaryAddons == true) 1 else activeId
        // Only the account/profile synchronizer may establish a UUID link.
        // Never attach an addon list to a profile merely because its name matches.
        val profile = profileManager.profiles.value.singleOrNull { it.id == effectiveId }
            ?: error("Profil d'extensions introuvable")
        val uuid = profile.cloudProfileId ?: error("Profil Cloudflare non lié")
        fun valid() = CloudflareTvAccountClient.account?.id == account.id &&
            profileManager.activeProfileId.value == activeId &&
            (if (profileManager.activeProfile?.usesPrimaryAddons == true) 1 else activeId) == effectiveId &&
            profileManager.profiles.value.singleOrNull { it.cloudProfileId == uuid }?.id == effectiveId
        check(valid()) { "Compte ou profil modifié" }
        val captured = addonPreferences.cloudSnapshot(effectiveId)
        var expected = captured
        val pendingKey = "${account.id}.local-addon-edit.$effectiveId"
        val pending = synchronized(localOutboxLock) { cloudStore.getString(pendingKey, "").orEmpty() }
        if (pending.isNotEmpty() && (':' !in pending || pending.substringBefore(':') == uuid)) cloudEngine.edited("${account.id}.$uuid", captured)
        val row = (if (uuid == knownProfileId && knownRows != null) knownRows else CloudflareTvAccountClient.syncRows(uuid)).firstOrNull {
            it.optString("category") == "addons" && it.optString("itemKey") == "installed"
        }
        val remote = row?.let {
            val items = if (it.optBoolean("deleted")) emptyList() else
                cloudJson.decodeFromString<List<CloudAddon>>(it.getJSONObject("payload").getJSONArray("items").toString())
            CloudAddonRow(it.optInt("revision"), items, it.optJSONObject("payload")?.optInt("defaultsVersion") ?: 0)
        }
        check(valid())
        val synchronizedSuccessfully = cloudEngine.synchronize("${account.id}.$uuid", captured, remote, write = { items, revision ->
            check(valid())
            val payload = buildJsonObject { put("items", cloudJson.encodeToJsonElement(items)); put("defaultsVersion", ADDON_DEFAULTS_VERSION) }.toString()
            require(payload.length <= 32000) { "Configuration des extensions trop volumineuse" }
            CloudflareTvAccountClient.writeSync(uuid, "addons", "installed", JSONObject(payload), revision)
        }, apply = { items ->
            if (!valid()) false else {
                val applied = addonPreferences.applyCloudSnapshot(effectiveId, expected, items, ::valid)
                if (applied) expected = items
                applied
            }
        })
        check(synchronizedSuccessfully) { "Extensions TV modifiées ; nouvelle tentative" }
        synchronized(localOutboxLock) {
            if (cloudStore.getString(pendingKey, "").orEmpty() == pending) cloudStore.edit().remove(pendingKey).apply()
        }
    }


    suspend fun pushToRemote(): Result<Unit> = runCatching {
        check(CloudflareTvAccountClient.enabled) { "Kovelyx Cloudflare non configuré" }
        synchronizeCloudAddons()
    }

    suspend fun getRemoteAddonUrls(): Result<List<String>> = runCatching {
        check(CloudflareTvAccountClient.enabled) { "Kovelyx Cloudflare non configuré" }
        synchronizeCloudAddons()
        addonPreferences.installedAddonUrls.first()
    }
}
