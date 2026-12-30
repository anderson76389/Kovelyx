package com.kovelyx.tv.core.auth

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TvSessionCheckTest {
    @Test
    fun onlyTheAccountServerConfirmsOrEndsASession() {
        assertEquals(TvSessionCheck.VERIFIED, classifyTvSessionCheck(200, "user", "user"))
        assertEquals(TvSessionCheck.REJECTED, classifyTvSessionCheck(401, "user", null))
        assertEquals(TvSessionCheck.REJECTED, classifyTvSessionCheck(200, "user", "other"))
    }

    @Test
    fun anOutageQuotaOrCaptivePortalNeverEndsASession() {
        listOf(302, 403, 404, 429, 500, 503, 530).forEach {
            assertEquals("HTTP $it", TvSessionCheck.UNREACHABLE, classifyTvSessionCheck(it, "user", null))
        }
        assertEquals(TvSessionCheck.UNREACHABLE, classifyTvSessionCheck(200, "user", null))
        assertEquals(TvSessionCheck.UNREACHABLE, classifyTvSessionCheck(200, "user", ""))
    }

    @Test
    fun onlyTemporaryFailuresAllowTheOfflineFallback() {
        listOf(408, 429, 500, 503).forEach { assertTrue(isTransientCloudStatus(it)) }
        listOf(200, 400, 401, 403, 404, 409).forEach { assertFalse(isTransientCloudStatus(it)) }
    }

    @Test
    fun verificationAttemptsSlowDownToFiveMinutes() {
        assertEquals(
            listOf(15_000L, 30_000L, 60_000L, 120_000L, 240_000L, 300_000L),
            (0..5).map(::tvSessionRecheckDelayMs)
        )
    }
}
