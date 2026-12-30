package com.kovelyx.tv.core.cloud

import com.kovelyx.debrid.DebridFailure
import com.kovelyx.debrid.DebridHttpReply
import com.kovelyx.debrid.DebridServiceException
import com.kovelyx.debrid.RealDebridCloudClient
import com.kovelyx.debrid.RealDebridTransport
import com.kovelyx.debrid.debridFailure
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RealDebridCloudLibraryProviderApiTest {
    private val calls = mutableListOf<String>()

    @Test fun listsFinishedTorrentsAndPlaysTheChosenFileWithoutTouchingTheAccount() = runTest {
        val api = provider()
        val items = api.listItems("personal-key").getOrThrow()
        assertEquals(listOf("Archive", "Film.mkv", "Pending", "Season"), items.map { it.name })
        val season = items.single { it.id == "PACK" }
        assertEquals(listOf("Season/Show.S01E01.mkv", "Season/Show.S01E02.mkv"), season.playableFiles.map { it.name })
        assertTrue(items.flatMap { it.files }.all { it.playbackUrl == null })
        assertEquals(0.5f, items.single { it.id == "WAIT" }.progressFraction)
        assertTrue(items.single { it.id == "RAR" }.files.isEmpty())
        // A single video needs no extra request.
        assertTrue(calls.none { it.endsWith("info/FILM") })

        val episode = api.resolvePlayback("personal-key", season, season.playableFiles[1])
        assertEquals("https://cdn.example/e2", (episode as CloudLibraryPlaybackResult.Success).url)
        val film = items.single { it.id == "FILM" }
        val movie = api.resolvePlayback("personal-key", film, film.playableFiles.single())
        assertEquals("https://cdn.example/film", (movie as CloudLibraryPlaybackResult.Success).url)
        assertTrue(api.resolvePlayback("personal-key", season, season.playableFiles[0].copy(id = "99")) is CloudLibraryPlaybackResult.NotPlayable)
        assertTrue(calls.none { "addMagnet" in it || "delete" in it || "selectFiles" in it })
    }

    @Test fun fileDetailsAreReadOnlyOnce() = runTest {
        val api = provider()
        api.listItems("personal-key")
        calls.clear()
        assertEquals(4, api.listItems("personal-key").getOrThrow().size)
        assertEquals(listOf("GET torrents?limit=100&page=1"), calls)
    }

    @Test fun aVeryLargeAccountIsCompletedByTheNextRefresh() = runTest {
        val api = RealDebridCloudLibraryProviderApi(RealDebridCloudClient(RealDebridTransport { _, path, _, _ ->
            DebridHttpReply(200, when (path) {
                "torrents?limit=100&page=1" -> packs(0 until 100)
                "torrents?limit=100&page=2" -> packs(100 until 130)
                else -> """{"status":"downloaded","links":["https://rd/1"],"files":[{"id":1,"path":"/a.mkv","bytes":10,"selected":1}]}"""
            })
        }))
        assertEquals(100, api.listItems("personal-key").getOrThrow().size)
        assertTrue(api.hasPendingItems)
        assertEquals(130, api.listItems("personal-key").getOrThrow().size)
        assertEquals(false, api.hasPendingItems)
    }

    private fun packs(ids: IntRange) = ids.joinToString(",", "[", "]") {
        """{"id":"P$it","filename":"Pack $it","bytes":1,"progress":100,"status":"downloaded","links":["https://rd/1","https://rd/2"]}"""
    }

    @Test fun anEmptyAccountIsNotAnError() = runTest {
        val api = RealDebridCloudLibraryProviderApi(RealDebridCloudClient(RealDebridTransport { _, _, _, _ -> DebridHttpReply(204, "") }))
        assertTrue(api.listItems("personal-key").getOrThrow().isEmpty())
    }

    @Test fun aRefusedKeyIsDistinguishedFromAnOutage() = runTest {
        fun answering(status: Int, body: String) = RealDebridCloudLibraryProviderApi(
            RealDebridCloudClient(RealDebridTransport { _, _, _, _ -> DebridHttpReply(status, body) }),
        )
        val refused = answering(401, """{"error":"bad_token","error_code":8}""").listItems("key").exceptionOrNull()
        assertEquals(DebridFailure.KeyRejected, refused?.debridFailure())
        val outage = answering(503, "<html>").listItems("key").exceptionOrNull()
        assertEquals(DebridFailure.Unavailable, outage?.debridFailure())
        assertEquals(DebridFailure.PremiumRequired, DebridServiceException(403, "PLAN_RESTRICTED_FEATURE").failure)
        assertEquals(DebridFailure.KeyRejected, DebridServiceException(200, "AUTH_BAD_APIKEY").failure)
        assertEquals(DebridFailure.Unavailable, IllegalStateException("offline").debridFailure())
    }

    private fun provider() = RealDebridCloudLibraryProviderApi(RealDebridCloudClient(RealDebridTransport { method, path, key, fields ->
        assertEquals("personal-key", key)
        calls += "$method $path"
        val body = when (path) {
            "torrents?limit=100&page=1" -> """[
                {"id":"PACK","filename":"Season","bytes":30,"progress":100,"status":"downloaded","links":["https://rd/1","https://rd/2","https://rd/3"]},
                {"id":"FILM","filename":"Film.mkv","bytes":20,"progress":100,"status":"downloaded","links":["https://rd/film"]},
                {"id":"RAR","filename":"Archive","bytes":20,"progress":100,"status":"downloaded","links":["https://rd/rar"]},
                {"id":"WAIT","filename":"Pending","bytes":20,"progress":50,"status":"downloading","links":[]}]"""
            "torrents/info/PACK" -> """{"status":"downloaded","links":["https://rd/1","https://rd/2","https://rd/3"],"files":[
                {"id":1,"path":"/Season/Show.S01E01.mkv","bytes":10,"selected":1},
                {"id":2,"path":"/Season/sample.mkv","bytes":1,"selected":0},
                {"id":3,"path":"/Season/Show.S01E02.mkv","bytes":10,"selected":1},
                {"id":4,"path":"/Season/info.txt","bytes":1,"selected":1}]}"""
            "torrents/info/FILM" -> """{"status":"downloaded","links":["https://rd/film"],"files":[{"id":1,"path":"/Film.mkv","bytes":20,"selected":1}]}"""
            "torrents/info/RAR" -> """{"status":"downloaded","links":["https://rd/rar"],"files":[
                {"id":1,"path":"/a.mkv","bytes":10,"selected":1},{"id":2,"path":"/b.mkv","bytes":10,"selected":1}]}"""
            "unrestrict/link" -> when (fields.single()) {
                "link" to "https://rd/2" -> """{"download":"https://cdn.example/e2","filename":"Show.S01E02.mkv","filesize":10}"""
                "link" to "https://rd/film" -> """{"download":"https://cdn.example/film"}"""
                else -> error("Unexpected link")
            }
            else -> error("Unexpected request")
        }
        DebridHttpReply(200, body)
    }))
}
