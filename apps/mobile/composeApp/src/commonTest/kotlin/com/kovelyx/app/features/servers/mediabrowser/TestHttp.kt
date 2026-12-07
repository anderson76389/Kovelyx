package com.kovelyx.app.features.servers.mediabrowser

import io.ktor.client.HttpClient
import io.ktor.client.engine.mock.MockEngine
import io.ktor.client.engine.mock.respond
import io.ktor.client.request.HttpRequestData
import io.ktor.http.HttpHeaders
import io.ktor.http.HttpStatusCode
import io.ktor.http.content.TextContent
import io.ktor.http.headersOf
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

internal class TestHttp(private val responder: (HttpRequestData) -> String = { error("Unexpected request ${it.url}") }) {
    // MockEngine can record requests from parallel library searches on different threads.
    private val recorded = MutableStateFlow<List<HttpRequestData>>(emptyList())
    val requests: List<HttpRequestData> get() = recorded.value

    val client = HttpClient(
        MockEngine { request ->
            recorded.update { it + request }
            respond(
                content = responder(request),
                status = HttpStatusCode.OK,
                headers = headersOf(HttpHeaders.ContentType, "application/json"),
            )
        },
    )
}

internal val HttpRequestData.text: String
    get() = (body as TextContent).text
