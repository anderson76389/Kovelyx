package com.kovelyx.app.core.cloud

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class SessionCheckTest {
    private fun check(status: Int, id: String? = "user", email: String? = "a@example.test") =
        classifySessionCheck(status, "user", "a@example.test", id, email)

    @Test
    fun `the account server alone confirms or ends a session`() {
        assertEquals(SessionCheck.Verified, check(200))
        assertEquals(SessionCheck.Rejected, check(401))
        assertEquals(SessionCheck.Rejected, check(200, id = "other"))
        assertEquals(SessionCheck.Rejected, check(200, email = "b@example.test"))
    }

    @Test
    fun `an outage or an exhausted quota never ends a session`() {
        listOf(302, 403, 404, 408, 429, 500, 502, 503, 530).forEach {
            assertEquals(SessionCheck.Unreachable, check(it), it.toString())
        }
    }

    @Test
    fun `a captive portal page neither confirms nor ends a session`() {
        assertEquals(SessionCheck.Unreachable, check(200, id = null, email = null))
        assertEquals(SessionCheck.Unreachable, check(200, id = ""))
    }

    @Test
    fun `only temporary failures allow the offline fallback`() {
        listOf(408, 429, 500, 503).forEach { assertTrue(isTransientCloudStatus(it)) }
        listOf(200, 400, 401, 403, 404, 409).forEach { assertFalse(isTransientCloudStatus(it)) }
    }

    @Test
    fun `verification attempts slow down to five minutes`() {
        assertEquals(
            listOf(15_000L, 30_000L, 60_000L, 120_000L, 240_000L, 300_000L, 300_000L),
            (0..6).map(::sessionRecheckDelayMs),
        )
        assertEquals(300_000L, sessionRecheckDelayMs(Int.MAX_VALUE))
    }
}
