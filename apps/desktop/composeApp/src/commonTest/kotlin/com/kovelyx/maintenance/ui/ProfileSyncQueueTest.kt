package com.kovelyx.maintenance.ui

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import kotlin.test.*

@OptIn(ExperimentalCoroutinesApi::class)
class ProfileSyncQueueTest {
    private val first = SyncTarget("one", 1, "profile-a")
    private val second = SyncTarget("one", 2, "profile-b")

    @Test fun quotaWaitNeverBlocksAnotherProfile() = runTest {
        var active = first
        val writes = mutableListOf<SyncTarget>()
        val queue = ProfileSyncQueue(this, { it == active }) {
            writes.add(it)
            if (it == first) error("HTTP 429")
        }
        queue.request(first)
        advanceTimeBy(10_001)
        active = second
        queue.request(second)
        queue.request(first)
        advanceTimeBy(10_001)
        assertEquals(listOf(first, second), writes)
        advanceUntilIdle()
        assertEquals(2, writes.size)
    }

    @Test fun noRetryAfterReassigningTheLocalSlot() = runTest {
        var active = first
        val writes = mutableListOf<SyncTarget>()
        val queue = ProfileSyncQueue(this, { it == active }) {
            writes.add(it)
            if (it == first) error("offline")
        }
        queue.request(first)
        advanceTimeBy(10_001)
        active = first.copy(cloud = "replacement")
        queue.request(active)
        active = active.copy(owner = "other")
        queue.request(active)
        advanceUntilIdle()
        assertEquals(listOf(first, active), writes)
    }

    @Test fun updatesDuringTransferAreCoalescedWithoutCancellingIt() = runTest {
        var started = 0
        var completed = 0
        val queue = ProfileSyncQueue(this, { true }) {
            started++
            delay(3_000)
            completed++
        }
        repeat(100) { queue.request(first) }
        advanceTimeBy(11_000)
        assertEquals(1, started)
        repeat(100) { queue.request(first) }
        advanceUntilIdle()
        assertEquals(2, completed)
        assertEquals(2, started)
    }

    @Test fun timeoutAndConflictDoNotKillLaterSync() = runTest {
        var tries = 0
        val queue = ProfileSyncQueue(this, { true }) {
            when (++tries) {
                1 -> withTimeout(1L) { delay(10) }
                2 -> error("HTTP 409")
                else -> Unit
            }
        }
        queue.request(first)
        advanceUntilIdle()
        assertEquals(3, tries)
        queue.request(first)
        runCurrent()
        advanceUntilIdle()
        assertEquals(4, tries)
    }
}
