package com.kovelyx.tv.data.local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class OfflineProfilePinTest {
    private val now = 1_000_000L
    private val saved = rememberedPin("profile", "1234", salt = "salt")

    @Test
    fun aCodeVerifiedOnlineOpensItsProfileOffline() {
        assertEquals(OfflinePinResult.Unlocked, saved.check("profile", "1234", now).first)
        assertEquals(OfflinePinResult.Refused(0), saved.check("profile", "0000", now).first)
        assertEquals(OfflinePinResult.Refused(0), saved.check("other", "1234", now).first)
        assertFalse(saved.toString().contains("1234"))
    }

    @Test
    fun aCodeNeverVerifiedOnThisTvStaysLocked() {
        assertEquals(OfflinePinResult.Unknown, null.check("profile", "1234", now).first)
        assertEquals(OfflinePinResult.Unknown, OfflineProfilePin(enabled = true).check("profile", "1234", now).first)
    }

    @Test
    fun wrongCodesAreSlowedDownEvenForTheRightCode() {
        var state: OfflineProfilePin? = saved
        repeat(5) { state = state.check("profile", "0000", now).second }
        assertEquals(OfflinePinResult.Refused(30), state.check("profile", "1234", now).first)
        val (result, reset) = state.check("profile", "1234", now + 30_000L)
        assertEquals(OfflinePinResult.Unlocked, result)
        assertEquals(saved, reset)
    }

    @Test
    fun serverFlagsReplaceLocksAndForgetRemovedCodes() {
        val merged = mergePinFlags(
            mapOf("a" to saved, "b" to saved, "gone" to saved),
            mapOf("a" to true, "b" to false, "new" to true)
        )
        assertEquals(setOf("a", "b", "new"), merged.keys)
        assertEquals(saved, merged["a"])
        assertEquals(OfflineProfilePin(enabled = false), merged["b"])
        assertEquals(OfflineProfilePin(enabled = true), merged["new"])
    }
}
