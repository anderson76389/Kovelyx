package com.kovelyx.app.core.cloud

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class CloudSyncProfileIdentityTest {
    private val a = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
    private val b = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
    private val links = listOf(1 to a, 2 to b)

    @Test fun matchingProfileCanReceiveItsOwnProgress() {
        assertTrue(cloudSyncMatchesProfile("owner", "owner", 1, 1, a, links))
        assertTrue(cloudSyncMatchesProfile("owner", "owner", 2, 2, b, links))
    }

    @Test fun delayedProgressCannotMoveFromProfileOneToProfileTwo() {
        assertFalse(cloudSyncMatchesProfile("owner", "owner", 1, 2, a, links))
        assertFalse(cloudSyncMatchesProfile("owner", "owner", 2, 2, a, links))
    }

    @Test fun duplicateUuidCannotMergeProfiles() {
        assertFalse(cloudSyncMatchesProfile("owner", "owner", 1, 1, a, listOf(1 to a, 2 to a)))
        assertFalse(cloudSyncMatchesProfile("owner", "owner", 2, 2, a, listOf(1 to a, 2 to a)))
    }

    @Test fun accountAndReusedLocalIdCannotAcceptOldSnapshot() {
        assertFalse(cloudSyncMatchesProfile("owner", "other", 1, 1, a, links))
        assertFalse(cloudSyncMatchesProfile("owner", null, 1, 1, a, links))
        assertFalse(cloudSyncMatchesProfile("owner", "owner", 1, 1, a, listOf(1 to b)))
        assertFalse(cloudSyncMatchesProfile("owner", "owner", 1, 1, a, listOf(1 to a, 1 to b)))
    }
}
