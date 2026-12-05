package com.kovelyx.tv.core.profile

import com.kovelyx.tv.domain.model.UserProfile
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class DeviceStartupProfilePolicyTest {
    private val a = UserProfile(id = 1, name = "A", avatarColorHex = "#000000", cloudProfileId = "uuid-a")
    private val b = UserProfile(id = 2, name = "B", avatarColorHex = "#ffffff", cloudProfileId = "uuid-b")
    private val profiles = listOf(a, b)
    private val key = deviceStartupKey(a, "owner")
    private val fixed = DeviceStartupPreference(key, false, true)

    @Test fun fixedProfileWinsOverLastUsedProfile() {
        assertEquals(a, resolveDeviceStartupProfile(profiles, fixed, 2, "owner", mapOf(1 to false, 2 to false)))
    }

    @Test fun protectedOrUnknownProfileRequiresManualSelection() {
        assertNull(resolveDeviceStartupProfile(profiles, fixed, 2, "owner", mapOf(1 to true)))
        assertNull(resolveDeviceStartupProfile(profiles, fixed, 2, "owner", emptyMap()))
        assertNull(resolveDeviceStartupProfile(profiles, fixed, 2, "owner", null))
    }

    @Test fun explicitlyUnlockedAndLockedFlagsBothSurviveTheOwnedProfileMapping() {
        val flags = resolveOwnedProfilePinStates(profiles, mapOf("uuid-a" to false, "uuid-b" to true))
        assertEquals(mapOf(1 to false, 2 to true), flags)
        assertEquals(a, resolveDeviceStartupProfile(profiles, fixed, 2, "owner", flags))
        val protectedPreference = DeviceStartupPreference(deviceStartupKey(b, "owner"), false, true)
        assertEquals(b, resolveDeviceStartupTarget(profiles, protectedPreference, 1, "owner"))
        assertNull(resolveDeviceStartupProfile(profiles, protectedPreference, 1, "owner", flags))
    }

    @Test fun unknownAndDuplicateRemoteIdentitiesCannotAcquireAnUnlockedFlag() {
        assertEquals(emptyMap<Int, Boolean>(), resolveOwnedProfilePinStates(profiles, emptyMap()))
        assertEquals(emptyMap<Int, Boolean>(), resolveOwnedProfilePinStates(
            listOf(a, b.copy(cloudProfileId = a.cloudProfileId)), mapOf("uuid-a" to false)))
    }

    @Test fun editingAnotherProfileChangesOnlyTheDevicePreference() {
        val initial = DeviceStartupPreference(deviceStartupKey(a, "owner"), false, true)
        val bKey = requireNotNull(deviceStartupKey(b, "owner"))
        assertEquals(initial, initial.withFixedProfile(bKey, false))
        val updated = initial.copy(rememberLast = true).withFixedProfile(bKey, true)
        assertEquals(DeviceStartupPreference(bKey, false, true), updated)
        assertEquals(DeviceStartupPreference(null, false, true), updated.withFixedProfile(bKey, false))
        assertEquals(b, resolveDeviceStartupTarget(profiles, updated, 1, "owner"))
        assertNull(resolveDeviceStartupProfile(profiles, updated, 1, "owner", mapOf(2 to true)))
    }

    @Test fun staleIdentityAndDuplicateUuidNeverOpenAnotherProfile() {
        assertNull(resolveDeviceStartupProfile(listOf(b), fixed, 2, "owner", mapOf(2 to false)))
        assertNull(resolveDeviceStartupProfile(profiles, fixed, 2, "other", mapOf(1 to false)))
        assertNull(resolveDeviceStartupProfile(listOf(a, b.copy(cloudProfileId = a.cloudProfileId)), fixed, 2, "owner", mapOf(1 to false, 2 to false)))
    }

    @Test fun localModeDoesNotOpenAnotherAccount() {
        val guest = a.copy(cloudProfileId = null)
        val local = DeviceStartupPreference(deviceStartupKey(guest, null), false, true)
        assertEquals(guest, resolveDeviceStartupProfile(listOf(guest), local, 1, null, emptyMap()))
        assertNull(resolveDeviceStartupProfile(listOf(a), local, 1, "owner", mapOf(1 to false)))
    }
}
