package com.kovelyx.tv.data.repository

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class MetaRequestSharingTest {
    @Test
    fun immediateFailureIsRegisteredBeforeExecutionAndDoesNotBlockRetry() = runBlocking {
        val pending = ConcurrentHashMap<String, Deferred<String?>>()
        val immediate = CoroutineScope(coroutineContext + Dispatchers.Unconfined)
        var calls = 0
        repeat(100) {
            val first = pending.shareMetaRequest("series", immediate) {
                assertTrue(pending.containsKey("series"))
                calls++
                null
            }
            first.await()
            assertFalse(pending.containsKey("series"))
            val retry = pending.shareMetaRequest("series", immediate) {
                calls++
                "resolved"
            }
            assertEquals("resolved", retry.await())
            assertTrue(pending.isEmpty())
        }
        assertEquals(200, calls)
    }

    @Test
    fun aLateCompletionCannotRemoveAnotherRequestForTheSameTitle() = runBlocking {
        val pending = ConcurrentHashMap<String, Deferred<String>>()
        val oldResult = CompletableDeferred<String>()
        val newResult = CompletableDeferred<String>()
        val old = pending.shareMetaRequest("series", this) { oldResult.await() }
        pending.clear()
        val replacement = pending.shareMetaRequest("series", this) { newResult.await() }
        oldResult.complete("old")
        assertEquals("old", old.await())
        assertSame(replacement, pending["series"])
        val secondCaller = pending.shareMetaRequest("series", this) { error("duplicate request") }
        assertSame(replacement, secondCaller)
        newResult.complete("new")
        assertEquals("new", secondCaller.await())
        assertTrue(pending.isEmpty())
    }
}
