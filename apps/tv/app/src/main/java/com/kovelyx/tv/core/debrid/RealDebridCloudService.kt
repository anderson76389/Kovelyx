package com.kovelyx.tv.core.debrid

import com.kovelyx.debrid.DebridHttpReply
import com.kovelyx.debrid.RealDebridCloudClient
import com.kovelyx.debrid.RealDebridTransport
import javax.inject.Inject
import javax.inject.Named
import javax.inject.Singleton
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.FormBody
import okhttp3.OkHttpClient
import okhttp3.Request

@Singleton
class RealDebridCloudService @Inject constructor(
    @Named("directDebrid") private val http: OkHttpClient,
) {
    internal val client = RealDebridCloudClient(RealDebridTransport { method, path, key, fields ->
        withContext(Dispatchers.IO) {
            val request = Request.Builder().url("https://api.real-debrid.com/rest/1.0/$path")
                .header("Authorization", "Bearer $key")
            if (method == "POST") {
                request.post(FormBody.Builder().apply { fields.forEach { (k, v) -> add(k, v) } }.build())
            }
            http.newCall(request.build()).execute().use { response ->
                DebridHttpReply(response.code, response.body?.string().orEmpty())
            }
        }
    })
}
