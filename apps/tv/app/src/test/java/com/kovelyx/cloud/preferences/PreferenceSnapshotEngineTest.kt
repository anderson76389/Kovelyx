package com.kovelyx.cloud.preferences

import com.kovelyx.cloud.catalogues.CatalogueStateStore
import com.kovelyx.maintenance.ui.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Test
import org.junit.Assert.*

class PreferenceSnapshotEngineTest {
    private suspend inline fun <reified T : Throwable> assertFailsWith(crossinline block: suspend () -> Unit) {
        try { block() } catch (error: Throwable) { if (error is T) return; throw error }
        fail("Expected " + T::class.simpleName)
    }

    private class Store : CatalogueStateStore {
        val data = mutableMapOf<String, String>()
        override fun load(key: String) = data[key]
        override fun compareAndSave(key: String, expected: String?, next: String): Boolean {
            if (data[key] != expected) return false
            data[key] = next; return true
        }
    }
    private val red = buildJsonObject { put("theme", "red") }
    private val blue = buildJsonObject { put("theme", "blue") }
    private class Remote(var row: PreferenceRow? = null) { var writes = 0; var lost = false; var conflict = false }
    private inner class Device(val remote: Remote, var local: JsonObject = JsonObject(emptyMap()), val owner: String = "owner", val profile: String = "profile") {
        val engine = PreferenceSnapshotEngine(Store())
        var active = true
        var failApply = false
        var duringPublish: (() -> Unit)? = null
        fun edit(value: JsonObject) { local = value; engine.edited(owner, profile, "visual") }
        suspend fun sync() = engine.synchronize(owner, profile, "visual", remote.row,
            current = { local }, apply = { expected, next ->
                if (local != expected) false else { local = next; if (failApply) error("Réception interrompue"); true }
            }, publish = { payload, revision ->
                if (remote.conflict) { remote.conflict = false; remote.row = PreferenceRow(blue, 1); error("Autre appareil publié en premier") }
                check(revision == (remote.row?.revision ?: 0))
                remote.row = PreferenceRow(payload, revision + 1); remote.writes++
                duringPublish?.also { duringPublish = null; it() }
                if (remote.lost) { remote.lost = false; error("Réponse perdue") }
            }, isCurrent = { active })
    }
    @Test fun desktopMobileAndTvReceiveThemeWithoutEchoWrites() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, red); assertTrue(pc.sync())
        val phone = Device(remote); val tv = Device(remote)
        assertTrue(phone.sync()); assertTrue(tv.sync())
        assertEquals(red, phone.local); assertEquals(red, tv.local)
        phone.edit(blue); assertTrue(phone.sync()); assertTrue(pc.sync()); assertTrue(tv.sync())
        assertEquals(blue, pc.local); assertEquals(blue, tv.local)
        repeat(3) { assertTrue(pc.sync()); assertTrue(phone.sync()); assertTrue(tv.sync()) }
        assertEquals(2, remote.writes)
    }
    @Test fun firstEmptyDeviceCannotOverwriteAConcurrentConfiguredDevice() = runBlocking {
        val d = Device(Remote()); d.remote.conflict = true
        assertFailsWith<IllegalStateException> { d.sync() }
        assertTrue(d.sync()); assertEquals(blue, d.local); assertEquals(0, d.remote.writes)
    }
    @Test fun firstLocalEditWinsOlderCloudValue() = runBlocking {
        val d = Device(Remote(PreferenceRow(red, 3))); d.edit(blue)
        assertTrue(d.sync()); assertEquals(blue, d.remote.row!!.payload)
    }
    @Test fun emptyValueIsAnExplicitRemovalAndReachesNewDevice() = runBlocking {
        val d = Device(Remote(), red); d.sync(); d.edit(JsonObject(emptyMap())); d.sync()
        val next = Device(d.remote, blue); assertTrue(next.sync()); assertEquals(JsonObject(emptyMap()), next.local)
    }
    @Test fun lostPublicationResponseDoesNotRepeatWrite() = runBlocking {
        val d = Device(Remote(), red); d.remote.lost = true
        assertFailsWith<IllegalStateException> { d.sync() }
        assertTrue(d.sync()); assertEquals(1, d.remote.writes)
    }
    @Test fun editDuringPublicationRemainsPending() = runBlocking {
        val d = Device(Remote(), red); d.duringPublish = { d.edit(blue) }
        assertFalse(d.sync()); assertTrue(d.sync()); assertEquals(blue, d.remote.row!!.payload)
    }
    @Test fun failedPartialReceptionCannotBeUploadedAsALocalChange() = runBlocking {
        val d = Device(Remote(), red); d.sync()
        d.remote.row = PreferenceRow(blue, 2); d.failApply = true
        assertFailsWith<IllegalStateException> { d.sync() }
        d.local = JsonObject(emptyMap()) // a partial local import must never become authoritative
        d.failApply = false
        assertTrue(d.sync()); assertEquals(blue, d.local); assertEquals(1, d.remote.writes)
    }
    @Test fun switchedAccountCannotPublish() = runBlocking {
        val d = Device(Remote(), red); d.active = false
        assertFailsWith<IllegalStateException> { d.sync() }; assertEquals(0, d.remote.writes)
    }
    @Test fun checkpointAndPendingChangesSurviveRestart() = runBlocking {
        val store = Store(); val engine = PreferenceSnapshotEngine(store)
        engine.edited("owner", "profile", "visual")
        var published: JsonObject? = null
        val restarted = PreferenceSnapshotEngine(store)
        assertTrue(restarted.synchronize("owner", "profile", "visual", PreferenceRow(red, 2),
            current = { blue }, apply = { _, _ -> throw AssertionError("Une modification locale ne doit pas être écrasée") },
            publish = { payload, revision -> assertEquals(2, revision); published = payload }, isCurrent = { true }))
        assertEquals(blue, published)
    }

    @Test fun profileSettingsMergeOfflineEditsAndClearSecondaryLanguage() = runBlocking {
        var row: PreferenceRow? = null
        var writes = 0
        val player = PortablePreferences.PLAYER
        val audio = "preferred_audio_language"
        val secondary = "subtitle_secondary_language"
        val bold = "subtitle_bold"
        class Client(var local: JsonObject) {
            val engine = PreferenceSnapshotEngine(Store())
            suspend fun cycle() = engine.synchronize("owner", "profile", player, row,
                current = { local },
                apply = { expected, next -> check(local == expected); local = next; true },
                publish = { payload, revision ->
                    check(revision == (row?.revision ?: 0))
                    row = PreferenceRow(payload, revision + 1)
                    writes++
                }, isCurrent = { true })
        }
        val pc = Client(buildJsonObject { put(audio, "fr"); put(secondary, "en"); put(bold, true) })
        val mobile = Client(buildJsonObject { put(secondary, "") })
        val tv = Client(buildJsonObject { put(secondary, "") })
        assertTrue(pc.cycle()); assertTrue(mobile.cycle()); assertTrue(tv.cycle())
        assertEquals(pc.local, tv.local)
        pc.local = JsonObject(pc.local + (audio to JsonPrimitive("original")))
        mobile.local = JsonObject(mobile.local + (bold to JsonPrimitive(false)))
        tv.local = JsonObject(tv.local + (secondary to JsonPrimitive("")))
        repeat(3) { assertTrue(pc.cycle()); assertTrue(mobile.cycle()); assertTrue(tv.cycle()) }
        assertEquals(4, writes)
        assertEquals(buildJsonObject { put(audio, "original"); put(bold, false); put(secondary, "") }, pc.local)
        assertEquals(pc.local, mobile.local); assertEquals(pc.local, tv.local)
    }

    @Test fun moduleSwitchesAndPrivateSettingsStaySeparate() {
        val feature = PortablePreferences.METADATA
        val disabled = buildJsonObject { put("tmdb_enabled", false) }
        val enabled = buildJsonObject { put("tmdb_enabled", true) }
        assertEquals(disabled, PortablePreferences.merge(feature, null, enabled, disabled, false))
        assertEquals(enabled, PortablePreferences.merge(feature, disabled, enabled, disabled, false))
        for (invalid in listOf(buildJsonObject { put("api_key", "test") },
            buildJsonObject { put("tmdb_enabled", "false") }, buildJsonObject { put("decoder", true) })) {
            assertTrue(runCatching { PortablePreferences.validate(feature, invalid) }.isFailure)
        }
    }

    @Test fun settingsSearchAndRecommendationEligibility() {
        for (query in listOf("syncro des catalogues", "synchro des historiques", "synchro hors ligne", "historique de visionnage", "clé TMDB verrouillée", "lock tdmb")) {
            val words = query.foldSettingText().split(" ")
            assertTrue(listOf("sync-status", "tmdb-api-key").any { key ->
                val index = settingAliases(key).foldSettingText()
                words.all { it in index }
            })
        }
        assertTrue("films recommandes" in settingAliases("tmdb-more-like-this").foldSettingText())
        assertEquals("sous titres a l ecran", "Sous-TITRES à l’écran".foldSettingText())
        assertTrue(allowProfileRecommendations(null, true, true))
        assertFalse(allowProfileRecommendations(false, true, true))
        assertFalse(allowProfileRecommendations(true, false, true))
        assertFalse(allowProfileRecommendations(null, true, false))
        data class Film(val id: Int, val type: String?, val title: String)
        val valid = Film(2, null, "Autre film")
        val results = listOf(Film(1, "movie", "Déjà ouvert"), valid, valid, Film(3, "tv", "Série"),
            Film(4, "movie", " "), Film(0, "movie", "Invalide"))
        assertEquals(listOf(valid), results.relatedTitles(1, "movie", { it.id }, { it.type }, { it.title }))
    }
}
