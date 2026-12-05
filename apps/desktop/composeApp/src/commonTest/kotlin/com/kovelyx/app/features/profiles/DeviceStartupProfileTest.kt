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

    @Test fun protectedFixedTargetIsRetainedForThePinPromptButNeverAutoOpened() {
        val protected = a.copy(pinEnabled = true)
        assertEquals(protected, resolveDeviceStartupTarget(listOf(protected, b), a.deviceStartupKey(), false, true, 2))
        assertNull(resolveDeviceStartupProfile(listOf(protected, b), a.deviceStartupKey(), false, true, 2))
        assertEquals(protected, resolveDeviceStartupTarget(listOf(protected, b), null, true, true, 1))
        assertNull(resolveDeviceStartupProfile(listOf(protected, b), null, true, true, 1))
    }

    @Test fun duplicateIdentityNeverChoosesAnArbitraryWorkspace() {
        val duplicate = a.copy(profileIndex = 3)
        assertNull(resolveDeviceStartupTarget(listOf(a, duplicate, b), a.deviceStartupKey(), false, true, 2))
        assertNull(resolveDeviceStartupTarget(listOf(a, duplicate, b), null, true, true, 1))
    }

    @Test fun editingAnInactiveProtectedProfileSetsOnlyTheDevicePreference() {
        val protected = b.copy(pinEnabled = true)
        val state = ProfileState(profiles = listOf(a, protected), activeProfile = a, rememberLastProfileEnabled = true)
        val updated = state.withFixedStartupProfileFor(protected, true)
        assertEquals(protected.deviceStartupKey(), updated.fixedStartupProfileKey)
        assertEquals(false, updated.rememberLastProfileEnabled)
        assertEquals(a, updated.activeProfile)
        assertEquals(state.profiles, updated.profiles)
        assertEquals(updated, updated.withFixedStartupProfileFor(a, false))
        assertNull(updated.withFixedStartupProfileFor(protected, false).fixedStartupProfileKey)
        assertEquals(updated, updated.withFixedStartupProfileFor(protected.copy(id = "different"), true))
        assertNull(resolveDeviceStartupProfile(updated.profiles, updated.fixedStartupProfileKey, false, true, a.profileIndex))
    }

    @Test fun rememberLastRemainsOptional() {
        assertEquals(b, resolveDeviceStartupProfile(listOf(a, b), null, true, true, 2))
        assertNull(resolveDeviceStartupProfile(listOf(a, b), null, false, true, 2))
    }
}
