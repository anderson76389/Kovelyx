package com.kovelyx.app.features.profiles

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class DeviceStartupProfileTest {
    private val a = NuvioProfile(id = "uuid-a", profileIndex = 1, name = "A")
    private val b = NuvioProfile(id = "uuid-b", profileIndex = 2, name = "B")

    @Test fun fixedProfileIgnoresLastUsedProfile() {
        assertEquals(a, resolveDeviceStartupProfile(listOf(a, b), a.deviceStartupKey(), false, true, 2))
    }

    @Test fun renamedAndReorderedProfileKeepsItsIdentity() {
        val moved = a.copy(profileIndex = 3, name = "New name")
        assertEquals(moved, resolveDeviceStartupProfile(listOf(b, moved), a.deviceStartupKey(), false, true, 2))
    }

    @Test fun deletedOrLockedProfileNeverOpensAnotherProfile() {
        assertNull(resolveDeviceStartupProfile(listOf(b), a.deviceStartupKey(), true, true, 2))
        assertNull(resolveDeviceStartupProfile(listOf(a.copy(pinEnabled = true), b), a.deviceStartupKey(), true, true, 2))
    }

    @Test fun rememberLastRemainsOptional() {
        assertEquals(b, resolveDeviceStartupProfile(listOf(a, b), null, true, true, 2))
        assertNull(resolveDeviceStartupProfile(listOf(a, b), null, false, true, 2))
    }
}
