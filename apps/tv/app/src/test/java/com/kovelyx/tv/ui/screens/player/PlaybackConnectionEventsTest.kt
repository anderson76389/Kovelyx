package com.kovelyx.tv.ui.screens.player

import java.io.IOException
import java.net.InetSocketAddress
import java.net.Proxy
import okhttp3.OkHttpClient
import okhttp3.Request
import org.junit.Assert.*
import org.junit.Test

class PlaybackConnectionEventsTest {
    @Test fun diagnosticsAreBoundedAndDoNotStoreHostsRangesOrFailureMessages() {
        val client = OkHttpClient()
        PlaybackConnectionEvents.clear()
        try {
            repeat(80) { i ->
                val request = Request.Builder().url("https://private-$i.invalid/")
                    .header("Range", "bytes=123456-").build()
                val call = client.newCall(request)
                val listener = PlaybackConnectionEvents.create(call)
                val error = IOException("private-message")
                if (i == 0) listener.canceled(call)
                listener.callStart(call)
                listener.connectFailed(call, InetSocketAddress.createUnresolved("private-$i.invalid", 443),
                    Proxy.NO_PROXY, null, error)
                listener.callFailed(call, error)
                listener.canceled(call)
            }
            val logs = PlaybackConnectionEvents.recentEvents()
            assertEquals(50, logs.size)
            assertFalse(logs.any { "private-" in it || "123456" in it })
            assertTrue(logs.last().contains("inflight=0 "))
        } finally {
            PlaybackConnectionEvents.clear()
        }
    }
}
