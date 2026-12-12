package com.kovelyx.tv.ui.screens.player

import okhttp3.Call
import okhttp3.Connection
import okhttp3.EventListener
import okhttp3.Handshake
import okhttp3.Protocol
import okhttp3.Response
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Proxy
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicInteger
import java.util.ArrayDeque

internal class PlaybackConnectionEventListener(
    private val id: Long
) : EventListener() {

    private var emitted = false

    private var callT0 = 0L
    private var dnsT0 = 0L
    private var connT0 = 0L
    private var tlsT0 = 0L

    private var dnsEndT = 0L
    private var connEndT = 0L
    private var headersT = 0L
    private var acqT = 0L

    private var dnsMs = -1L
    private var connMs = -1L
    private var tlsMs = -1L
    private var headersMs = -1L

    private var opens = 0
    private var proto: String? = null
    private var inflightAtStart = -1
    private var code = -1

    private fun now() = System.nanoTime() / 1_000_000L

    @Synchronized
    override fun callStart(call: Call) {
        if (emitted || inflightAtStart >= 0) return
        callT0 = now()
        inflightAtStart = PlaybackConnectionEvents.enter()
    }

    override fun dnsStart(call: Call, domainName: String) {
        dnsT0 = now()
    }

    override fun dnsEnd(call: Call, domainName: String, inetAddressList: List<InetAddress>) {
        dnsEndT = now()
        dnsMs = if (dnsT0 > 0L) (dnsEndT - dnsT0).coerceAtLeast(0L) else -1L
    }

    override fun connectStart(call: Call, inetSocketAddress: InetSocketAddress, proxy: Proxy) {
        opens += 1
        connT0 = now()
    }

    override fun secureConnectStart(call: Call) {
        tlsT0 = now()
    }

    override fun secureConnectEnd(call: Call, handshake: Handshake?) {
        tlsMs = if (tlsT0 > 0L) (now() - tlsT0).coerceAtLeast(0L) else -1L
    }

    override fun connectEnd(
        call: Call,
        inetSocketAddress: InetSocketAddress,
        proxy: Proxy,
        protocol: Protocol?
    ) {
        connEndT = now()
        connMs = if (connT0 > 0L) (connEndT - connT0).coerceAtLeast(0L) else -1L
        if (protocol != null) proto = protocol.toString()
    }

    override fun connectFailed(
        call: Call,
        inetSocketAddress: InetSocketAddress,
        proxy: Proxy,
        protocol: Protocol?,
        ioe: IOException
    ) {
        connMs = if (connT0 > 0L) (now() - connT0).coerceAtLeast(0L) else -1L
        val msg = "NET_CONN id=$id connectFailed after ${connMs}ms err=${ioe.javaClass.simpleName}"
        PlaybackConnectionEvents.recordEvent(msg)
    }

    override fun connectionAcquired(call: Call, connection: Connection) {
        acqT = now()
        if (proto == null) proto = connection.protocol().toString()
    }

    override fun responseHeadersEnd(call: Call, response: Response) {
        headersT = now()
        headersMs = if (callT0 > 0L) (headersT - callT0).coerceAtLeast(0L) else -1L
        code = response.code
    }

    override fun callEnd(call: Call) {
        emit("ok")
    }

    override fun callFailed(call: Call, ioe: IOException) {
        emit("failed")
    }

    override fun canceled(call: Call) {
        emit("canceled")
    }

    @Synchronized
    private fun emit(outcome: String) {
        if (emitted) return
        emitted = true
        if (inflightAtStart >= 0) PlaybackConnectionEvents.exit()

        val totalMs = if (callT0 > 0L) (now() - callT0).coerceAtLeast(0L) else -1L
        val protoLabel = proto ?: "unknown"
        val preDnsMs = if (dnsT0 > 0L && callT0 > 0L) (dnsT0 - callT0).coerceAtLeast(0L) else -1L
        val routeMs = if (dnsEndT > 0L && connT0 > 0L) (connT0 - dnsEndT).coerceAtLeast(0L) else -1L
        val ttfbMs = if (connEndT > 0L && headersT > 0L) (headersT - connEndT).coerceAtLeast(0L) else -1L
        val acqToHdrMs = if (acqT > 0L && headersT > 0L) (headersT - acqT).coerceAtLeast(0L) else -1L
        val logLine = "NET_CONN id=$id outcome=$outcome pooled=${opens == 0} opens=$opens " +
            "dns=${dnsMs}ms connect=${connMs}ms tls=${tlsMs}ms " +
            "headers=${headersMs}ms total=${totalMs}ms " +
            "preDns=${preDnsMs}ms route=${routeMs}ms ttfb=${ttfbMs}ms acqToHdr=${acqToHdrMs}ms " +
            "inflight=$inflightAtStart " +
            "code=$code proto=$protoLabel"
        PlaybackConnectionEvents.recordEvent(logLine)
    }
}

internal object PlaybackConnectionEvents : EventListener.Factory {
    private val seq = AtomicLong(0L)

    private val inflightTotal = AtomicInteger(0)
    private val recentLogs = ArrayDeque<String>()
    private const val MAX_RECENT_LOGS = 50

    @Synchronized
    fun recordEvent(msg: String) {
        if (recentLogs.size == MAX_RECENT_LOGS) recentLogs.removeFirst()
        recentLogs.addLast(msg)
    }

    @Synchronized
    fun recentEvents(): List<String> = recentLogs.toList()

    // Requests already in flight still own their counters until completion.
    @Synchronized
    fun clear() = recentLogs.clear()

    fun enter(): Int = inflightTotal.getAndIncrement()

    fun exit() { inflightTotal.decrementAndGet() }

    override fun create(call: Call): EventListener =
        PlaybackConnectionEventListener(seq.incrementAndGet())
}
