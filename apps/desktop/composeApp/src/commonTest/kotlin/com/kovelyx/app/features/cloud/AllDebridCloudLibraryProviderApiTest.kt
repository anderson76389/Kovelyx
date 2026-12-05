package com.kovelyx.app.features.cloud

import com.kovelyx.debrid.AllDebridClient
import com.kovelyx.debrid.AllDebridTransport
import com.kovelyx.debrid.DebridHttpReply
import com.kovelyx.app.features.debrid.DebridProviders
import com.kovelyx.app.features.debrid.DebridProviderCapability
import com.kovelyx.app.features.debrid.supports
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlin.test.assertFalse

class AllDebridCloudLibraryProviderApiTest {
    @Test fun existingAccountFilesAndSavedLinksAreReadWithoutUploadingOrUnlocking() = runTest {
        val calls = mutableListOf<String>()
        val api = provider(calls)
        assertTrue(DebridProviders.AllDebrid.supports(DebridProviderCapability.CloudLibrary))
        val items = api.listItems("personal-key").getOrThrow()
        assertEquals(3, items.size)
        val ready = items.single { it.id == "42" }
        assertEquals(listOf("folder/video.mp4"), ready.playableFiles.map { it.name })
        assertTrue(ready.files.all { it.playbackUrl == null })
        assertEquals(0.5f, items.single { it.id == "43" }.progressFraction)
        assertTrue(items.single { it.id == "43" }.playableFiles.isEmpty())
        val saved = items.single { it.type == CloudLibraryItemType.WebDownload }
        assertTrue(saved.playableFiles.single().playbackUrl == null)
        assertFalse(saved.id.contains("https://"))
        assertEquals(listOf("magnet/status", "magnet/files", "user/links"), calls)
        val result = api.resolvePlayback("personal-key", ready, ready.playableFiles.single())
        assertTrue(result is CloudLibraryPlaybackResult.Success)
        assertEquals(listOf("magnet/files", "link/unlock"), calls.takeLast(2))
        val savedResult = api.resolvePlayback("personal-key", saved, saved.playableFiles.single())
        assertTrue(savedResult is CloudLibraryPlaybackResult.Success)
        assertEquals(listOf("user/links", "link/unlock"), calls.takeLast(2))
        assertTrue(api.resolvePlayback("personal-key", ready, ready.playableFiles.single().copy(id = "missing")) is CloudLibraryPlaybackResult.NotPlayable)
        assertEquals("magnet/files", calls.last())
        assertTrue(calls.none { it == "magnet/upload" || it == "magnet/delete" })
    }

    @Test fun anAuthenticationErrorDoesNotBecomeAnEmptySuccessfulLibrary() = runTest {
        val api = AllDebridCloudLibraryProviderApi(AllDebridClient(AllDebridTransport { _, _, _ ->
            DebridHttpReply(401, """{"status":"error","error":{"code":"AUTH_BAD_APIKEY"}}""")
        }))
        assertTrue(api.listItems("wrong-key").isFailure)
    }

    private fun provider(calls: MutableList<String>) =
        AllDebridCloudLibraryProviderApi(AllDebridClient(AllDebridTransport { endpoint, key, fields ->
            assertEquals("personal-key", key)
            calls += endpoint
            val data = when (endpoint) {
                "magnet/status" -> """{"magnets":[{"id":42,"filename":"Video","size":1000,"status":"Ready","statusCode":4},{"id":43,"filename":"Pending","size":1000,"downloaded":500,"status":"Downloading","statusCode":1}]}"""
                "magnet/files" -> {
                    assertEquals(listOf("id[]" to "42"), fields)
                    """{"magnets":[{"id":"42","files":[{"n":"folder","e":[{"n":"video.mp4","s":1000,"l":"https://alldebrid.com/f/one"},{"n":"notes.txt","s":5,"l":"https://alldebrid.com/f/two"}]}]}]}"""
                }
                "user/links" -> """{"links":[{"filename":"saved.mp4","size":1000,"date":123,"host":"example","link":"https://example.test/secret"}]}"""
                "link/unlock" -> {
                    assertTrue(fields.single().second in listOf("https://alldebrid.com/f/one", "https://example.test/secret"))
                    """{"link":"https://cdn.example/video.mp4","filesize":1000}"""
                }
                else -> error("Unexpected API request")
            }
            DebridHttpReply(200, """{"status":"success","data":$data}""")
        }))
}
