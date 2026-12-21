package com.kovelyx.tv.ui.util

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class DpadIdleTest {
    @Test fun highRateHoldLandsOnceAfterLastRepeatEvenWithoutKeyUp() = runTest {
        var last = 0L
        var checks = 0
        var landed = -1L
        val timer = launch {
            awaitDpadIdle(160L) { checks++; testScheduler.currentTime - last }
            landed = testScheduler.currentTime
        }
        repeat(300) {
            delay(10)
            last = testScheduler.currentTime
            assertEquals(-1L, landed)
        }
        timer.join()
        assertEquals(3160L, landed)
        assertTrue(checks < 25)
    }

    @Test fun explicitReleaseCancelsThePendingLanding() = runTest {
        val timer = launch {
            awaitDpadIdle(160L) { testScheduler.currentTime }
            fail("Double landing after key up")
        }
        delay(70)
        timer.cancel()
        timer.join()
        assertTrue(timer.isCancelled)
    }
}
