package com.kovelyx.cloud.catalogues

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Test
import org.junit.Assert.*


class CatalogueSnapshotEngineTest {
    private suspend inline fun <reified T : Throwable> assertFailsWith(crossinline block: suspend () -> Unit) {
        try { block() } catch (error: Throwable) { if (error is T) return; throw error }
        fail("Expected " + T::class.simpleName)
    }
    private class Store : CatalogueStateStore {
        val data = mutableMapOf<String, String>()
        override fun load(key: String) = data[key]
        override fun compareAndSave(key: String, expected: String?, next: String): Boolean {
            if (data[key] != expected) return false
            data[key] = next
            return true
        }
    }
    // Deterministic test digest: production supplies SHA-256 through native storage.
    private fun digest(bytes: ByteArray): String {
        var a = 1469598103934665603L
        bytes.forEach { a = (a xor it.toLong()) * 1099511628211L }
        return a.toULong().toString(16).padStart(16, '0').repeat(4)
    }
    private inner class Remote : CatalogueRemote {
        var head: CatalogueHead? = null
        val pieces = mutableMapOf<String, MutableList<CatalogueChunk>>()
        var losePublishResponse = false
        var reads = 0
        var writes = 0
        var duringWrite: (() -> Unit)? = null
        override suspend fun putChunk(profile: String, kind: String, hash: String, chunk: CatalogueChunk) {
            writes++
            val list = pieces.getOrPut(hash) { mutableListOf() }
            list.removeAll { it.index == chunk.index }; list.add(chunk)
            duringWrite?.also { duringWrite = null; it() }
        }
        override suspend fun readChunks(profile: String, kind: String, hash: String): List<CatalogueChunk> {
            reads++; return pieces[hash].orEmpty()
        }
        override suspend fun publish(profile: String, kind: String, head: CatalogueHead) {
            check(head.revision == (this.head?.revision ?: 0))
            this.head = head.copy(revision = head.revision + 1)
            if (losePublishResponse) { losePublishResponse = false; error("Publication reçue, réponse perdue") }
        }
    }
    private val one = """[{"id":"one","title":"Ma collection","folders":[{"id":"f","title":"Films","sources":[{"provider":"addon","addonId":"kaptain","catalogId":"films","type":"movie"}]}]}]"""
    private val two = """[{"id":"two","title":"Autre appareil","folders":[]}]"""
    private inner class Device(val remote: Remote, var text: String = "[]", val kind: String = "collections") {
        val engine = CatalogueSnapshotEngine(Store(), ::digest, remote)
        var exports = 0
        var applies = 0
        var active = true
        fun edit(next: String) { text = next; engine.edited("owner", 1, "uuid", kind) }
        suspend fun sync(): Boolean = engine.synchronize("owner", 1, "uuid", kind, remote.head,
            current = { exports++; text }, apply = { expected, next ->
                if (text != expected) false else { applies++; text = next; true }
            }, isCurrent = { active })
    }

    @Test fun supersededUploadNeverPublishesObsoleteManifest() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, one)
        assertTrue(pc.sync())
        val initial = remote.head
        val before = remote.writes
        pc.edit(one.replace("Films", "x".repeat(13000)))
        remote.duringWrite = { pc.edit(two) }
        assertFalse(pc.sync())
        assertEquals(initial, remote.head)
        assertEquals(before + 1, remote.writes)
        assertTrue(pc.sync())
        val another = Device(remote)
        assertTrue(another.sync())
        assertEquals(Json.parseToJsonElement(two), Json.parseToJsonElement(another.text))
    }

    @Test fun cancelledSessionCannotPublishEvenAfterLastChunk() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, one)
        remote.duringWrite = { pc.active = false }
        assertFailsWith<IllegalStateException> { pc.sync() }
        assertNull(remote.head)
        pc.active = true
        assertTrue(pc.sync())
        assertEquals(1, remote.head?.revision)
    }

    @Test fun repeatedOfflineEditsConvergeAcrossFourDevicesWithoutIdleTraffic() = runBlocking {
        val remote = Remote()
        val devices = List(4) { Device(remote) }
        devices.first().edit(one)
        for (device in devices) assertTrue(device.sync())
        repeat(100) { round ->
            val editor = devices[round % 4]
            val offline = devices[(round + 1) % 4]
            val title = "Collection " + round
            val folder = "Cinéma " + round
            val source = Json.parseToJsonElement(editor.text).jsonArray.single().jsonObject
            val child = source.getValue("folders").jsonArray.single().jsonObject
            editor.edit(JsonArray(listOf(JsonObject(source + ("title" to JsonPrimitive(title))))).toString())
            val folders = JsonArray(listOf(JsonObject(child + ("title" to JsonPrimitive(folder)))))
            offline.edit(JsonArray(listOf(JsonObject(source + ("folders" to folders)))).toString())
            assertTrue(editor.sync())
            assertFalse(offline.sync())
            assertTrue(offline.sync())
            for (device in devices) {
                assertTrue(device.sync())
                assertEquals(offline.text, device.text)
                assertTrue(device.text.contains(title) && device.text.contains(folder))
            }
            val traffic = remote.reads to remote.writes
            repeat(3) { for (device in devices) assertTrue(device.sync()) }
            assertEquals(traffic, remote.reads to remote.writes)
        }
    }

    @Test fun offlineEditDoesNotEraseAnotherDevicesAdditionOrResurrectItsDeletion() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, one)
        val phone = Device(remote)
        val tv = Device(remote)
        assertTrue(pc.sync()); assertTrue(phone.sync()); assertTrue(tv.sync())
        phone.edit(one.replace("Films", "Films favoris"))
        pc.edit(one.dropLast(1) + "," + two.drop(1))
        assertTrue(pc.sync())
        repeat(2) { phone.sync() }
        assertTrue(tv.sync())
        assertTrue(tv.text.contains("Films favoris"))
        assertTrue(tv.text.contains("Autre appareil"))
        phone.edit(phone.text.replace("Films favoris", "Cinéma"))
        pc.edit(one.replace("Films", "Films favoris"))
        assertFalse(pc.sync()) // An intervening cloud change requires a rebase before publish.
        assertTrue(pc.sync())
        repeat(2) { phone.sync() }
        assertTrue(tv.sync())
        assertTrue(tv.text.contains("Cinéma"))
        assertFalse(tv.text.contains("Autre appareil"))
        val writes = remote.writes
        repeat(3) { assertTrue(phone.sync()); assertTrue(tv.sync()) }
        assertEquals(writes, remote.writes)
    }

    @Test fun separateFolderEditsSurviveOfflineAndReorderedCloud() = runBlocking {
        val remote = Remote()
        val initial = """[{"id":"c","folders":[{"id":"a","title":"Films"},{"id":"b","title":"Séries"}]}]"""
        val pc = Device(remote, initial)
        val tv = Device(remote)
        assertTrue(pc.sync()); repeat(2) { tv.sync() }; assertTrue(pc.sync())
        tv.edit(tv.text.replace("Films", "Films TV"))
        val rows = Json.parseToJsonElement(pc.text.replace("Séries", "Séries PC")).jsonArray.first().jsonObject
        pc.edit(JsonArray(listOf(JsonObject(rows + ("folders" to JsonArray(rows["folders"]!!.jsonArray.reversed()))))).toString())
        assertTrue(pc.sync()); repeat(2) { tv.sync() }; assertTrue(pc.sync())
        val folders = Json.parseToJsonElement(pc.text).jsonArray.first().jsonObject["folders"]!!.jsonArray
        assertEquals(listOf("Séries PC", "Films TV"), folders.map { it.jsonObject["title"]!!.jsonPrimitive.content })
    }

    @Test fun missingLocalCatalogueIsRecoveredEvenWhenCloudRevisionIsUnchanged() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, one); assertTrue(pc.sync())
        val phone = Device(remote); assertTrue(phone.sync())
        assertTrue(phone.text.contains("Ma collection"))
        val writes = remote.writes
        phone.text = "[]" // restored checkpoint with missing/reset local storage
        assertTrue(phone.sync())
        assertTrue(phone.text.contains("Ma collection"))
        assertEquals(writes, remote.writes)
        phone.edit("[]") // intentional removal must still win
        assertTrue(phone.sync())
        assertTrue(pc.sync()); assertEquals("[]", pc.text)
    }

    @Test fun unicodeBoundaryPreservesExactText() {
        val text = "x".repeat(5999) + "😀" + "é".repeat(6000)
        val parts = splitCatalogue(text)
        assertEquals(text, parts.joinToString("") { it.text })
        assertTrue(parts.all { it.text.length <= 6000 && it.text.last().code !in 0xD800..0xDBFF })
    }

    @Test fun importTransfersDefinitionsAndIdleDoesNoExtraWork() = runBlocking {
        val remote = Remote(); val pc = Device(remote, one); assertTrue(pc.sync())
        val tv = Device(remote); assertTrue(tv.sync())
        assertEquals(Json.parseToJsonElement(one), Json.parseToJsonElement(tv.text))
        val reads = remote.reads; val writes = remote.writes; val exports = tv.exports
        repeat(10) { assertTrue(tv.sync()) }
        assertEquals(reads, remote.reads); assertEquals(writes, remote.writes); assertEquals(exports + 10, tv.exports) // One local integrity check per poll, no network transfer.
    }

    @Test fun initialMigrationKeepsEachDevicesCollectionsThenSyncsDeletion() = runBlocking {
        val remote = Remote(); val pc = Device(remote, one); assertTrue(pc.sync())
        val tv = Device(remote, two)
        assertFalse(tv.sync()) // Union must first be published on the next pass.
        assertTrue(tv.sync()); assertTrue(pc.sync())
        assertEquals(setOf("one", "two"), Json.parseToJsonElement(pc.text).jsonArray.map { it.jsonObject["id"]!!.jsonPrimitive.content }.toSet())
        pc.edit("[]"); assertTrue(pc.sync()); assertTrue(tv.sync())
        assertEquals("[]", tv.text)
    }

    @Test fun missingOrCorruptChunkNeverReplacesLocalCollection() = runBlocking {
        val remote = Remote(); assertTrue(Device(remote, one).sync())
        val tv = Device(remote, two)
        remote.pieces[remote.head!!.sha256] = mutableListOf(CatalogueChunk(0, "[]"))
        assertFailsWith<IllegalArgumentException> { tv.sync() }
        assertEquals(two, tv.text); assertEquals(0, tv.applies)
    }

    @Test fun localEditDuringUploadIsRetriedWithoutLosingIt() = runBlocking {
        val remote = Remote(); val pc = Device(remote, one)
        remote.duringWrite = { pc.edit(two) }
        assertFalse(pc.sync()); assertEquals(two, pc.text)
        assertTrue(pc.sync())
        val tv = Device(remote); assertTrue(tv.sync())
        assertEquals(Json.parseToJsonElement(two), Json.parseToJsonElement(tv.text))
    }

    @Test fun lostPublishResponseDoesNotResurrectReplacedInitialCollection() = runBlocking {
        val remote = Remote(); val pc = Device(remote, one)
        remote.losePublishResponse = true
        assertFailsWith<IllegalStateException> { pc.sync() }
        pc.edit(two)
        assertTrue(pc.sync())
        val tv = Device(remote); assertTrue(tv.sync())
        assertEquals(Json.parseToJsonElement(two), Json.parseToJsonElement(tv.text))
    }

    @Test fun accountChangeBeforeReceiveDoesNotApplyOtherOwnersData() = runBlocking {
        val remote = Remote(); assertTrue(Device(remote, one).sync())
        val tv = Device(remote, two); tv.active = false
        assertFailsWith<IllegalStateException> { tv.sync() }
        assertEquals(two, tv.text); assertEquals(0, tv.applies)
    }

    @Test fun offlineReorderKeepsRemoteVisibilityAndUnknownFields() {
        val changes = LayoutChanges(::digest)
        val a = """{"addon_id":"a","type":"movie","catalog_id":"movies","enabled":true}"""
        val b = """{"is_collection":true,"collection_id":"b","enabled":true}"""
        val initial = """{"items":[$a,$b]}"""
        val local = """{"items":[$b,$a]}"""
        val remote = """{"future":42,"items":[$a,$b]}""".replaceFirst("\"enabled\":true", "\"enabled\":false,\"new_option\":1")
        val merged = Json.parseToJsonElement(changes.merge(changes.checkpoint(initial), local, remote)).jsonObject
        val rows = merged.getValue("items").jsonArray
        assertEquals(42, merged.getValue("future").jsonPrimitive.int)
        assertEquals("b", rows[0].jsonObject.getValue("collection_id").jsonPrimitive.content)
        assertEquals(1, rows[1].jsonObject.getValue("new_option").jsonPrimitive.int)
        assertFalse(rows[1].jsonObject.getValue("enabled").jsonPrimitive.boolean)
    }

    @Test fun offlineVisibilityKeepsRemoteOrderTitleAndNewRows() = runBlocking {
        val remote = Remote()
        val a = """{"is_collection":true,"collection_id":"a","enabled":true,"custom_title":"A","order":0}"""
        val b = """{"is_collection":true,"collection_id":"b","enabled":true,"custom_title":"B","order":1}"""
        val c = """{"is_collection":true,"collection_id":"c","enabled":false,"order":2}"""
        val pc = Device(remote, """{"hide_unreleased_content":false,"items":[$a,$b]}""", "layout")
        val tv = Device(remote, """{"items":[]}""", "layout")
        val phone = Device(remote, """{"items":[]}""", "layout")
        assertTrue(pc.sync()); assertTrue(tv.sync()); assertTrue(phone.sync())
        tv.edit(tv.text.replaceFirst("\"enabled\":true", "\"enabled\":false"))
        val first = b.replace("B", "Cinéma").replace("1}", "0}")
        val second = a.replace("A", "Films").replace("0}", "1}")
        pc.edit("""{"hide_unreleased_content":true,"items":[$first,$second,$c]}""")
        assertTrue(pc.sync())
        repeat(2) { tv.sync() }
        assertTrue(phone.sync()); assertTrue(pc.sync())
        val result = Json.parseToJsonElement(phone.text).jsonObject
        val rows = result.getValue("items").jsonArray.map { it.jsonObject }
        assertEquals(listOf("b","a","c"), rows.map { it.getValue("collection_id").jsonPrimitive.content })
        assertEquals("Films", rows[1].getValue("custom_title").jsonPrimitive.content)
        assertFalse(rows[1].getValue("enabled").jsonPrimitive.boolean)
        assertTrue(result.getValue("hide_unreleased_content").jsonPrimitive.boolean)
        val writes = remote.writes
        repeat(3) { assertTrue(pc.sync()); assertTrue(tv.sync()); assertTrue(phone.sync()) }
        assertEquals(writes, remote.writes)
    }

    @Test fun layoutEditPreservesUnknownFieldsAndUnavailableCatalogues() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, """{"items":[{"addon_id":"a","type":"movie","catalog_id":"x","enabled":true,"order":0,"future_option":true},{"addon_id":"b","type":"series","catalog_id":"y","order":1}],"future_root":"preserved"}""", "layout")
        assertTrue(pc.sync())
        val tv = Device(remote, """{"items":[]}""", "layout"); assertTrue(tv.sync())
        tv.edit("""{"items":[{"addon_id":"a","type":"movie","catalog_id":"x","enabled":false,"order":0}]}""")
        assertTrue(tv.sync())
        val published = remote.readChunks("uuid", "layout", remote.head!!.sha256).joinToString("") { it.text }
        val obj = Json.parseToJsonElement(published).jsonObject
        assertEquals("preserved", obj["future_root"]!!.jsonPrimitive.content)
        assertEquals(2, obj["items"]!!.jsonArray.size)
        assertEquals(false, obj["items"]!!.jsonArray[0].jsonObject["enabled"]!!.jsonPrimitive.boolean)
        assertEquals(true, obj["items"]!!.jsonArray[0].jsonObject["future_option"]!!.jsonPrimitive.boolean)
    }

    @Test fun sameSourceWithDesktopDecorativeIdAndTvEncodingIsNotDuplicated() {
        val desktop = """[{"id":"one","title":"Collection","folders":[{"id":"f","title":"Films","sources":[{"id":"src-legacy","name":"Films","title":"Liste","provider":"addon","addonId":"kaptain","type":"movie","catalogId":"films","genre":null}]}]}]"""
        val tv = """[{"id":"one","title":"Collection","folders":[{"id":"f","title":"Films","sources":[{"provider":"addon","addonId":"kaptain","type":"movie","catalogId":"films"}]}]}]"""
        val tmdbDesktop = """[{"id":"one","title":"Collection","folders":[{"id":"f","title":"Films","sources":[{"id":"src-legacy","name":"Top 10","title":"Liste","genre":"Top 10 Movies","provider":"tmdb","tmdbSourceType":"LIST","tmdbId":123,"mediaType":"MOVIE","sortBy":"original","filters":{"year":null}}]}]}]"""
        val tmdbTv = """[{"id":"one","title":"Collection","folders":[{"id":"f","title":"Films","sources":[{"provider":"tmdb","tmdbSourceType":"LIST","tmdbId":123,"mediaType":"MOVIE","sortBy":"original","filters":{}}]}]}]"""
        for ((remote, local) in listOf(desktop to tv, tmdbDesktop to tmdbTv)) {
            for (preferLocal in listOf(true, false)) {
                val merged = Json.parseToJsonElement(mergeInitialCatalogue("collections", remote, local, preferLocal)).jsonArray
                assertEquals(1, merged[0].jsonObject["folders"]!!.jsonArray[0].jsonObject["sources"]!!.jsonArray.size)
            }
        }
    }

    @Test fun distinctNestedSourceTitlesAreNotDeduplicated() {
        val a = """[{"id":"one","folders":[{"id":"f","sources":[{"provider":"tmdb","filters":{"title":"A"}}]}]}]"""
        val b = a.replace("\"A\"", "\"B\"")
        val merged = Json.parseToJsonElement(mergeInitialCatalogue("collections", a, b, false)).jsonArray
        assertEquals(2, merged[0].jsonObject["folders"]!!.jsonArray[0].jsonObject["sources"]!!.jsonArray.size)
    }

    @Test fun missingManifestAfterSyncDoesNotRecreateOrOverwriteRemoteData() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, one)
        assertTrue(pc.sync())
        val saved = remote.head
        val writes = remote.writes
        remote.head = null
        pc.edit(two)
        assertFalse(pc.sync())
        assertNull(remote.head)
        assertEquals(writes, remote.writes)
        assertEquals(two, pc.text)
        remote.head = saved
        assertTrue(pc.sync())
        assertEquals(2, remote.head?.revision)
    }

    @Test fun validDigestDoesNotAllowNestedCredentialsFromCloud() = runBlocking {
        val remote = Remote()
        val pc = Device(remote, one)
        assertTrue(pc.sync())
        val bad = """[{"id":"one","folders":[{"id":"f","access_token":"private"}]}]"""
        val bytes = bad.encodeToByteArray()
        val hash = digest(bytes)
        remote.pieces[hash] = splitCatalogue(bad).toMutableList()
        remote.head = CatalogueHead(hash, 1, bytes.size, 2)
        assertFailsWith<IllegalArgumentException> { pc.sync() }
        assertEquals(one, pc.text)
        assertEquals(0, pc.applies)
        assertEquals(1, remote.writes)
    }

    @Test fun oversizedOrCredentialPayloadNeverUploads() = runBlocking {
        for (payload in listOf("""[{"api_key":"private"}]""", """[{"id":"c","tmdbKey":"private"}]""",
            """[{"id":"c","trakt_client_id":"private"}]""", "[\"" + "x".repeat(CATALOGUE_MAX_BYTES) + "\"]")) {
            val remote = Remote(); val pc = Device(remote, payload)
            assertFailsWith<IllegalArgumentException> { pc.sync() }
            assertEquals(0, remote.writes)
        }
    }
}
