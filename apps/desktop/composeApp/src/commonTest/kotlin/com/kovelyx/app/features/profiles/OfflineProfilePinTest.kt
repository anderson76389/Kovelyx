package com.kovelyx.app.features.profiles

import kotlin.test.Test
import kotlin.test.assertEquals

class OfflineProfilePinTest {
    private val cached = CachedProfilePinPayload(salt = "salt", digest = "digest", profileId = "p1")
    private val now = 1_000_000L

    private fun failures(count: Int) = (1..count).fold(cached) { state, _ -> state.afterFailure(now) }

    @Test
    fun `wrong codes are slowed down from the fifth attempt`() {
        assertEquals(0, failures(4).retryAfterSeconds(now))
        assertEquals(30, failures(5).retryAfterSeconds(now))
        assertEquals(60, failures(6).retryAfterSeconds(now))
        assertEquals(900, failures(50).retryAfterSeconds(now))
        assertEquals(0, failures(5).retryAfterSeconds(now + 30_000L))
    }

    @Test
    fun `the right code resets the counter`() {
        assertEquals(cached, failures(7).afterSuccess())
    }

    @Test
    fun `moving the clock back does not extend the wait`() {
        assertEquals(900, failures(5).retryAfterSeconds(0L))
    }

    @Test
    fun `only unambiguous profiles of the account have a known lock state`() {
        val profiles = listOf(
            NuvioProfile(id = "p1", userId = "u", profileIndex = 1, name = "A", pinEnabled = true),
            NuvioProfile(id = "p2", userId = "u", profileIndex = 2, name = "B"),
            NuvioProfile(id = "", userId = "u", profileIndex = 3, name = "C"),
            NuvioProfile(id = "p4", userId = "other", profileIndex = 4, name = "D"),
            NuvioProfile(id = "p5", userId = "u", profileIndex = 5, name = "E"),
            NuvioProfile(id = "p5", userId = "u", profileIndex = 6, name = "F", pinEnabled = true),
        )
        assertEquals(mapOf("p1" to true, "p2" to false), savedProfilePinStates(profiles, "u"))
    }
}
