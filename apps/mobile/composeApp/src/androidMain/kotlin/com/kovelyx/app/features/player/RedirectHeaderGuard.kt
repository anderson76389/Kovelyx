package com.kovelyx.app.features.player

import okhttp3.Interceptor
import okhttp3.Response

/** Keep caller-supplied credentials on the original scheme, host and port. */
internal object RedirectHeaderGuard : Interceptor {
    private val transferable = setOf("accept", "accept-encoding", "accept-language", "range", "user-agent")

    fun canForward(name: String): Boolean = name.lowercase() in transferable

    override fun intercept(chain: Interceptor.Chain): Response {
        val original = chain.call().request()
        val request = chain.request()
        val origin = original.url
        val target = request.url
        if (origin.scheme == target.scheme && origin.host == target.host && origin.port == target.port) {
            return chain.proceed(request)
        }
        val redirected = request.newBuilder()
        for (name in original.headers.names()) {
            if (!canForward(name) && !name.equals("Host", ignoreCase = true)) {
                redirected.removeHeader(name)
            }
        }
        return chain.proceed(redirected.build())
    }
}
