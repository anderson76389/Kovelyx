package com.kovelyx.tv.core.sync

import android.content.Context
import androidx.datastore.preferences.core.*
import com.kovelyx.cloud.catalogues.CatalogueStateStore
import com.kovelyx.cloud.preferences.*
import com.kovelyx.tv.BuildConfig
import com.kovelyx.tv.core.auth.CloudflareTvAccountClient
import com.kovelyx.tv.core.plugin.PluginManager
import com.kovelyx.tv.core.poster.CustomPosterScreen
import com.kovelyx.tv.core.profile.ProfileManager
import com.kovelyx.tv.data.local.PluginDataStore
import com.kovelyx.tv.data.local.ProfileDataStoreFactory
import com.kovelyx.tv.domain.model.RemotePluginInfo
import dagger.hilt.android.qualifiers.ApplicationContext
import javax.inject.Inject
import javax.inject.Provider
import javax.inject.Singleton
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*
import org.json.JSONObject

@Singleton
class CloudflareTvPreferencesSync @Inject constructor(
    @ApplicationContext context: Context,
    private val profiles: ProfileManager,
    private val factory: ProfileDataStoreFactory,
    private val plugins: PluginDataStore,
    private val manager: Provider<PluginManager>,
) {
    private val prefs = context.getSharedPreferences("kovelyx_cloud_preferences", Context.MODE_PRIVATE)
    private val lock = Any()
    private val engine = PreferenceSnapshotEngine(object : CatalogueStateStore {
        override fun load(key: String) = synchronized(lock) { prefs.getString(key, null) }
        override fun compareAndSave(key: String, expected: String?, next: String) = synchronized(lock) {
            if (prefs.getString(key, null) != expected) false else { prefs.edit().putString(key, next).apply(); true }
        }
    })
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val requests = Channel<Int>(Channel.CONFLATED)
    @Volatile private var applying = false
    private val pluginFeature = "plugin_repositories_v1"
    private val resumeFeature = "visual_continue_watching_v1"
    private val posterFeature = "visual_custom_poster_v1"
    private val metadataFeature = "metadata_language_v1"
    private val posterPatternKey = stringPreferencesKey("custom_poster_url_pattern")
    private val posterScreensKey = stringPreferencesKey("custom_poster_enabled_screens")
    private val metadataLanguageKey = stringPreferencesKey("tmdb_language")
    private fun posterSettings(preferences: Preferences) = buildJsonObject {
        put("pattern", preferences[posterPatternKey].orEmpty())
        val raw = preferences[posterScreensKey]
        val screens = CustomPosterScreen.fromStorageValue(raw)
        put("screens", JsonArray(if (raw == null) emptyList() else CustomPosterScreen.toKeys(screens).sorted().map(::JsonPrimitive)))
        put("allScreens", raw == null)
    }
    private fun metadataSettings(preferences: Preferences) = buildJsonObject {
        put("language", preferences[metadataLanguageKey] ?: "fr")
    }
    private val resumeKeys = setOf("use_episode_thumbnails_in_cw", "show_unaired_next_up", "blur_continue_watching_next_up")
    private fun resumeSettings(preferences: Preferences) = buildJsonObject {
        for (key in resumeKeys) preferences[booleanPreferencesKey(key)]?.let { put(key, it) }
    }
    private fun resumeFields(payload: JsonObject?): JsonObject {
        val content = payload?.get("value")?.jsonPrimitive?.content.orEmpty()
        return if (content.isBlank()) buildJsonObject {} else Json.parseToJsonElement(content).jsonObject
    }

    private fun portable(feature: String, prefs: Preferences) = buildJsonObject {
        if (feature == PortablePreferences.SOURCE) {
            val stored = prefs[stringPreferencesKey("more_like_this_source")]
            put("more_like_this_source", com.kovelyx.tv.data.local.recommendationsSourceFromStorage(stored).name)
        } else {
            val keys = if (feature == PortablePreferences.METADATA) PortablePreferences.metadata else PortablePreferences.flags
            for (key in keys) prefs[booleanPreferencesKey(key)]?.let { put(key, it) }
            if (feature == PortablePreferences.PLAYER) for (key in PortablePreferences.languages) {
                val value = prefs[stringPreferencesKey(key)]
                if (value != null || key in PortablePreferences.optional) put(key, value.orEmpty())
            }
        }
    }

    init {
        for ((feature, store) in PortablePreferences.stores) {
            scope.launch {
                profiles.activeProfileId.collectLatest { pid ->
                    factory.get(pid, store).data.map { portable(feature, it) }.distinctUntilChanged().drop(1).collect {
                        if (!applying) edited(feature, pid)
                    }
                }
            }
        }
        scope.launch {
            profiles.activeProfileId.collectLatest { pid ->
                factory.get(pid, "layout_settings").data.map(::resumeSettings).distinctUntilChanged().drop(1).collect {
                    if (!applying) edited(resumeFeature, pid)
                }
            }
        }
        scope.launch {
            profiles.activeProfileId.collectLatest { pid ->
                factory.get(pid, "theme_settings").data.map { theme(it) }.distinctUntilChanged().drop(1).collect {
                    if (!applying) edited("visual_theme_v1", pid)
                }
            }
        }
        scope.launch {
            profiles.activeProfileId.collectLatest { pid ->
                factory.get(pid, "layout_settings").data.map(::posterSettings).distinctUntilChanged().drop(1).collect {
                    if (!applying) edited(posterFeature, pid)
                }
            }
        }
        scope.launch {
            profiles.activeProfileId.collectLatest { pid ->
                factory.get(pid, "tmdb_settings").data.map(::metadataSettings).distinctUntilChanged().drop(1).collect {
                    if (!applying) edited(metadataFeature, pid)
                }
            }
        }
        scope.launch {
            for (pid in requests) {
                delay(900)
                try { synchronize(pid) }
                catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { /* Main D1 worker also retries while the profile is active. */ }
            }
        }
    }
    fun edited(feature: String = pluginFeature, pid: Int = profiles.activeProfileId.value) {
        if (!CloudflareTvAccountClient.enabled || applying) return
        val owner = CloudflareTvAccountClient.account?.id ?: return
        val uuid = profiles.profiles.value.firstOrNull { it.id == pid }?.cloudProfileId ?: return
        engine.edited(owner, uuid, feature)
        requests.trySend(pid)
    }
    private fun theme(preferences: Preferences): JsonObject = buildJsonObject {
        fun text(key: String) { preferences[stringPreferencesKey(key)]?.let { value ->
            put(key, buildJsonObject { put("type", "string"); put("value", value) })
        } }
        text("selected_theme"); text("custom_theme_colors")
        preferences[booleanPreferencesKey("amoled_mode")]?.let { value ->
            put("amoled_enabled", buildJsonObject { put("type", "boolean"); put("value", value) })
        }
    }
    private suspend fun pluginSnapshot(): JsonObject {
        val byId = plugins.repositories.first().associateBy { it.id }
        return buildJsonObject {
        put("repositories", JsonArray(plugins.repositories.first().map { repo -> buildJsonObject {
            put("url", repo.url); put("name", repo.name); put("repo_type", repo.type.name)
        } }))
        put("disabled", JsonArray(plugins.scrapers.first().filter { !it.enabled }.map { JsonPrimitive(byId[it.repositoryId]?.url.orEmpty() + "|" + it.filename) }))
        put("enabled", plugins.pluginsEnabled.first()); put("group", plugins.groupStreamsByRepository.first())
    }
    }
    suspend fun synchronize(pid: Int, linked: String? = null, knownRows: List<JSONObject>? = null): Boolean {
        val owner = CloudflareTvAccountClient.account?.id ?: return true
        val uuid = linked ?: profiles.profiles.value.firstOrNull { it.id == pid }?.cloudProfileId ?: return false
        fun current() = CloudflareTvAccountClient.account?.id == owner && profiles.activeProfileId.value == pid &&
            profiles.profiles.value.firstOrNull { it.id == pid }?.cloudProfileId == uuid
        val rows = (knownRows ?: CloudflareTvAccountClient.syncRows(uuid)).map { Json.parseToJsonElement(it.toString()).jsonObject }
        val features = if (BuildConfig.FLAVOR.contains("full", true) && profiles.activeProfile?.usesPrimaryPlugins != true)
            listOf("visual_theme_v1", resumeFeature, posterFeature, metadataFeature, pluginFeature)
            else listOf("visual_theme_v1", resumeFeature, posterFeature, metadataFeature)
        var ready = true
        for (feature in PortablePreferences.stores.keys + features) {
            try {
                suspend fun snapshot() = when (feature) {
                    in PortablePreferences.stores -> portable(feature, factory.get(pid, PortablePreferences.stores.getValue(feature)).data.first())
                    pluginFeature -> pluginSnapshot()
                    resumeFeature -> resumeSettings(factory.get(pid, "layout_settings").data.first())
                    posterFeature -> posterSettings(factory.get(pid, "layout_settings").data.first())
                    metadataFeature -> metadataSettings(factory.get(pid, "tmdb_settings").data.first())
                    else -> theme(factory.get(pid, "theme_settings").data.first())
                }
                val fullRow = preferenceRow(rows, feature)
                val themeKeys = setOf("selected_theme", "custom_theme_colors", "amoled_enabled")
                val row = fullRow?.let {
                    when (feature) {
                        "visual_theme_v1" -> it.copy(payload = JsonObject(it.payload.filterKeys(themeKeys::contains)))
                        resumeFeature -> it.copy(payload = JsonObject(resumeFields(it.payload).filterKeys(resumeKeys::contains)))
                        else -> it
                    }
                }
                val done = engine.synchronize(owner, uuid, feature, row, current = { check(current()); snapshot() },
                    apply = { expected, next ->
                        check(current())
                        if (snapshot() != expected) false else {
                            applying = true
                            try {
                                if (feature in PortablePreferences.stores) {
                                    factory.get(pid, PortablePreferences.stores.getValue(feature)).edit { values ->
                                        check(current() && portable(feature, values) == expected)
                                        for ((key, element) in next) {
                                            val value = element.jsonPrimitive
                                            if (!value.isString) values[booleanPreferencesKey(key)] = value.boolean
                                            else if (value.content.isEmpty()) values.remove(stringPreferencesKey(key))
                                            else values[stringPreferencesKey(key)] = value.content
                                        }
                                    }
                                } else if (feature == pluginFeature) {
                                    val pluginManager = manager.get()
                                    val repos = next["repositories"]?.jsonArray.orEmpty().map { it.jsonObject }
                                    require(repos.size <= 100)
                                    pluginManager.isSyncingFromRemote = true
                                    try {
                                        if (repos.isEmpty()) plugins.repositories.first().forEach { check(current()); pluginManager.removeRepository(it.id) }
                                        else pluginManager.reconcileWithRemoteRepoUrls(repos.map { RemotePluginInfo(it["url"]!!.jsonPrimitive.content, it["repo_type"]?.jsonPrimitive?.content) })
                                        check(current())
                                        val installed = plugins.repositories.first().map { it.url }.toSet()
                                        check(repos.all { it["url"]!!.jsonPrimitive.content in installed }) { "Module indisponible : reprise nécessaire" }
                                        val disabled = next["disabled"]?.jsonArray.orEmpty().map { it.jsonPrimitive.content }.toSet()
                                        val byId = plugins.repositories.first().associateBy { it.id }
                                        plugins.saveScrapers(plugins.scrapers.first().map { it.copy(enabled = it.manifestEnabled && (byId[it.repositoryId]?.url.orEmpty() + "|" + it.filename) !in disabled) })
                                        plugins.setPluginsEnabled(next["enabled"]?.jsonPrimitive?.booleanOrNull ?: true)
                                        plugins.setGroupStreamsByRepository(next["group"]?.jsonPrimitive?.booleanOrNull ?: false)
                                    } finally { pluginManager.isSyncingFromRemote = false }
                                } else if (feature == posterFeature) {
                                    val pattern = next["pattern"]?.jsonPrimitive?.contentOrNull.orEmpty()
                                    require(pattern.length <= 8192)
                                    val all = next["allScreens"]?.jsonPrimitive?.booleanOrNull == true
                                    val keys = next["screens"]?.jsonArray.orEmpty().map { it.jsonPrimitive.content }.toSet()
                                    factory.get(pid, "layout_settings").edit { values ->
                                        check(current())
                                        if (pattern.isBlank()) values.remove(posterPatternKey) else values[posterPatternKey] = pattern
                                        val stored = if (all) null else CustomPosterScreen.toStorageValue(CustomPosterScreen.fromKeys(keys))
                                        if (stored == null) values.remove(posterScreensKey) else values[posterScreensKey] = stored
                                    }
                                } else if (feature == metadataFeature) {
                                    val language = next["language"]?.jsonPrimitive?.contentOrNull ?: error("Langue absente")
                                    require(language.length <= 35 && (language.isEmpty() || language.matches(Regex("[A-Za-z0-9-]+"))))
                                    factory.get(pid, "tmdb_settings").edit { values ->
                                        check(current())
                                        values[metadataLanguageKey] = language
                                    }
                                } else if (feature == resumeFeature) {
                                    factory.get(pid, "layout_settings").edit { values ->
                                        check(current())
                                        for (key in resumeKeys) {
                                            val preference = booleanPreferencesKey(key)
                                            val flag = next[key]?.jsonPrimitive?.booleanOrNull
                                            if (flag == null) values.remove(preference) else values[preference] = flag
                                        }
                                    }
                                } else {
                                    factory.get(pid, "theme_settings").edit { values ->
                                        check(current())
                                        for (key in listOf("selected_theme", "custom_theme_colors")) {
                                            val localKey = stringPreferencesKey(key)
                                            val value = next[key]?.jsonObject?.get("value")?.jsonPrimitive?.content
                                            if (value == null) values.remove(localKey) else values[localKey] = value
                                        }
                                        val amoled = next["amoled_enabled"]?.jsonObject?.get("value")?.jsonPrimitive?.booleanOrNull
                                        if (amoled == null) values.remove(booleanPreferencesKey("amoled_mode")) else values[booleanPreferencesKey("amoled_mode")] = amoled
                                    }
                                }
                                check(current()); true
                            } finally { applying = false }
                        }
                    }, publish = { value, revision ->
                        check(current())
                        // Retain mobile-only theme fields when this TV changes its common theme.
                        val payload = when (feature) {
                            "visual_theme_v1" -> JsonObject((fullRow?.payload.orEmpty() - themeKeys) + value)
                            resumeFeature -> buildJsonObject {
                                put("value", JsonObject((resumeFields(fullRow?.payload) - resumeKeys) + value).toString())
                            }
                            else -> value
                        }
                        CloudflareTvAccountClient.writeSync(uuid, "profile_settings", feature, JSONObject(payload.toString()), revision)
                    }, isCurrent = ::current)
                if (!done) ready = false
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                check(current())
                ready = false
            }
        }
        return ready
    }
}
