package com.kovelyx.tv.core.debrid

import com.kovelyx.debrid.DebridFailure
import com.kovelyx.debrid.debridFailure
import com.kovelyx.tv.core.cloud.CloudLibraryItemType
import com.kovelyx.tv.core.cloud.CloudLibraryPlaybackResult
import com.kovelyx.tv.core.cloud.TorboxCloudLibraryProviderApi
import com.kovelyx.tv.data.local.DebridSettingsDataStore
import com.kovelyx.tv.data.remote.api.PremiumizeApi
import com.kovelyx.tv.data.remote.api.RealDebridApi
import com.kovelyx.tv.data.remote.api.TorboxApi
import com.kovelyx.tv.domain.model.DebridSettings
import com.kovelyx.tv.domain.model.Stream
import com.kovelyx.tv.domain.model.StreamClientResolve
import com.squareup.moshi.Moshi
import com.squareup.moshi.kotlin.reflect.KotlinJsonAdapterFactory
import io.mockk.every
import io.mockk.mockk
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import retrofit2.Retrofit
import retrofit2.converter.moshi.MoshiConverterFactory

/** Real HTTP and JSON against a local server that answers like the official documentation. */
class DebridHttpContractTest {
    private val server = MockWebServer()
    private val calls = CopyOnWriteArrayList<String>()
    private var answer: (RecordedRequest) -> MockResponse = { json(404, "{}") }

    @Before fun start() {
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                calls += "${request.method} ${request.requestUrl!!.encodedPath}"
                return answer(request)
            }
        }
        server.start()
    }

    @After fun stop() = server.shutdown()

    @Test fun torboxLibraryKeepsTorrentsWhenUsenetIsNotInThePlan() = runTest {
        answer = { request ->
            when (request.requestUrl!!.encodedPath) {
                "/v1/api/torrents/mylist" -> ok("[${torrent(5)},$DOWNLOADING]")
                "/v1/api/usenet/mylist" ->
                    json(403, """{"success":false,"error":"PLAN_RESTRICTED_FEATURE","detail":"upgrade","data":null}""")
                "/v1/api/webdl/mylist" -> ok("[]")
                "/v1/api/torrents/requestdl" -> {
                    assertEquals("5", request.requestUrl!!.queryParameter("torrent_id"))
                    assertEquals("7", request.requestUrl!!.queryParameter("file_id"))
                    ok("\"https://cdn.example/episode\"")
                }
                else -> json(404, "{}")
            }
        }
        val api = TorboxCloudLibraryProviderApi(service(TorboxApi::class.java))
        val items = api.listItems("key").getOrThrow()
        assertEquals(2, items.size)
        val pack = items.single { it.id == "5" }
        assertEquals(CloudLibraryItemType.Torrent, pack.type)
        val result = api.resolvePlayback("key", pack, pack.playableFiles.single())
        assertEquals("https://cdn.example/episode", (result as CloudLibraryPlaybackResult.Success).url)
    }

    @Test fun torboxOutageIsNotARefusedKey() = runTest {
        val api = TorboxCloudLibraryProviderApi(service(TorboxApi::class.java))
        answer = { json(503, """{"success":false,"error":"AUTH_UNAVAILABLE","detail":"later","data":null}""") }
        assertEquals(DebridFailure.Unavailable, api.listItems("key").exceptionOrNull()?.debridFailure())
        answer = { json(401, """{"success":false,"error":"BAD_TOKEN","detail":"invalid","data":null}""") }
        assertEquals(DebridFailure.KeyRejected, api.listItems("key").exceptionOrNull()?.debridFailure())
    }

    @Test fun torboxPlaysTheRequestedEpisodeOrSaysItIsNotCached() = runTest {
        val resolver = TorboxDirectDebridResolver(
            settings(DebridSettings(enabled = true, torboxApiKey = "key")), service(TorboxApi::class.java), TorboxFileSelector(),
        )
        answer = { request ->
            when (request.requestUrl!!.encodedPath) {
                "/v1/api/torrents/createtorrent" -> {
                    assertTrue("add_only_if_cached" in request.body.readUtf8())
                    ok("""{"hash":"h","torrent_id":5,"auth_id":"a"}""")
                }
                "/v1/api/torrents/myitem" -> ok(torrent(5))
                "/v1/api/torrents/requestdl" -> ok("\"https://cdn.example/${request.requestUrl!!.queryParameter("file_id")}\"")
                else -> json(404, "{}")
            }
        }
        val played = resolver.resolve(episode(DebridProviders.TORBOX_ID), 1, 7)
        assertEquals("https://cdn.example/7", (played as DirectDebridResolveResult.Success).url)

        answer = { json(404, """{"success":false,"error":"DOWNLOAD_NOT_CACHED","detail":"Torrent not found in cache.","data":null}""") }
        assertEquals(DirectDebridResolveResult.NotCached, resolver.resolve(episode(DebridProviders.TORBOX_ID), 1, 7))
    }

    @Test fun anUnreadableCacheAnswerMeansUnknown() = runTest {
        val service = LocalDebridService(service(TorboxApi::class.java), mockk<PremiumizeApi>())
        val account = DebridServiceCredential(DebridProviders.Torbox, "key")
        answer = { ok("""{"AAA":{"name":"n","size":3,"hash":"AAA"}}""") }
        assertEquals(setOf("aaa"), service.checkCached(account, listOf("aaa", "bbb"))?.keys)
        answer = { json(200, "null") }
        assertNull(service.checkCached(account, listOf("aaa")))
    }

    @Test fun realDebridSelectsOnlyTheEpisodeAndCleansUpWhenItIsNotCached() = runTest {
        val resolver = RealDebridDirectDebridResolver(
            settings(DebridSettings(enabled = true, realDebridApiKey = "key")), service(RealDebridApi::class.java), RealDebridFileSelector(),
        )
        for (cached in listOf(true, false)) {
            calls.clear()
            var selected: String? = null
            answer = { request ->
                val path = request.requestUrl!!.encodedPath
                when {
                    path.endsWith("/addMagnet") -> json(201, """{"id":"ABC","uri":"https://api/x"}""")
                    path.endsWith("/selectFiles/ABC") -> {
                        selected = request.body.readUtf8()
                        MockResponse().setResponseCode(204)
                    }
                    path.endsWith("/info/ABC") -> json(200, info(selected != null, cached))
                    path.endsWith("/unrestrict/link") -> json(200, """{"filename":"Show.S01E07.mkv","filesize":7,"download":"https://dl.example/7"}""")
                    else -> MockResponse().setResponseCode(204)
                }
            }
            val result = resolver.resolve(episode(DebridProviders.REAL_DEBRID_ID), 1, 7)
            assertEquals("files=7", selected)
            assertEquals(!cached, calls.any { it.startsWith("DELETE") })
            if (cached) assertEquals("https://dl.example/7", (result as DirectDebridResolveResult.Success).url)
            else assertEquals(DirectDebridResolveResult.NotCached, result)
        }
    }

    private fun info(selected: Boolean, cached: Boolean): String {
        val status = if (!selected) "waiting_files_selection" else if (cached) "downloaded" else "downloading"
        val files = (1..10).joinToString(",") { """{"id":$it,"path":"/Show/Show.S01E${"%02d".format(it)}.mkv","bytes":$it,"selected":0}""" }
        val links = if (selected && cached) "\"https://real-debrid.com/d/7\"" else ""
        return """{"id":"ABC","filename":"Show","status":"$status","files":[$files],"links":[$links]}"""
    }

    private fun torrent(id: Int) = """{"id":$id,"hash":"h","name":"Show S01","magnet":null,"size":9,"download_state":"cached","progress":1,
        "download_finished":true,"cached":true,"expires_at":null,"files":[
        {"id":1,"md5":null,"name":"Show S01/info.nfo","size":1,"mimetype":"text/plain","short_name":"info.nfo","opensubtitles_hash":null},
        {"id":7,"md5":null,"name":"Show S01/Show.S01E07.mkv","size":8,"mimetype":"video/x-matroska","short_name":"Show.S01E07.mkv"}]}"""

    private fun ok(data: String) = json(200, """{"success":true,"error":null,"detail":"ok","data":$data}""")

    private fun json(code: Int, body: String) =
        MockResponse().setResponseCode(code).setHeader("Content-Type", "application/json").setBody(body)

    private fun <T> service(type: Class<T>): T = Retrofit.Builder()
        .baseUrl(server.url("/"))
        .addConverterFactory(MoshiConverterFactory.create(Moshi.Builder().add(KotlinJsonAdapterFactory()).build()))
        .build()
        .create(type)

    private fun settings(value: DebridSettings): DebridSettingsDataStore =
        mockk<DebridSettingsDataStore>().also { every { it.settings } returns flowOf(value) }

    private fun episode(service: String) = Stream(
        name = "Show", title = null, description = null, url = null, ytId = null, infoHash = null, fileIdx = null,
        externalUrl = null, behaviorHints = null, addonName = "Addon", addonLogo = null,
        clientResolve = StreamClientResolve(
            type = "debrid", infoHash = "842783e3005495d5d1637f5364b59343c7844707", fileIdx = null, magnetUri = null,
            sources = null, torrentName = null, filename = null, mediaType = "series", mediaId = null, mediaOnlyId = null,
            title = null, season = 1, episode = 7, service = service, serviceIndex = null, serviceExtension = null, isCached = true,
        ),
    )

    private companion object {
        const val DOWNLOADING = """{"id":6,"hash":"h","name":"Other","magnet":null,"size":0,"active":true,"download_state":"downloading","progress":0.5,"files":null,"cached":false,"expires_at":null}"""
    }
}
