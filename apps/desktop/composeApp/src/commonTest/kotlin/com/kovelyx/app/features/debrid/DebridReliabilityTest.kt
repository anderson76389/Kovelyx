package com.kovelyx.app.features.debrid

import com.kovelyx.app.features.cloud.itemsUnlessPlanRestricted
import com.kovelyx.app.features.streams.StreamClientResolve
import com.kovelyx.debrid.DebridFailure
import com.kovelyx.debrid.DebridServiceException
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class DebridReliabilityTest {
    @Test fun onlyTheServiceCanRejectAKey() = runTest {
        assertEquals(DebridCredentialCheck.Valid, checkDebridCredential { true })
        assertEquals(DebridCredentialCheck.Rejected, checkDebridCredential { false })
        assertEquals(DebridCredentialCheck.Rejected, checkDebridCredential { throw DebridServiceException(200, "AUTH_BAD_APIKEY") })
        assertEquals(DebridCredentialCheck.Unreachable, checkDebridCredential { throw DebridServiceException(503, "") })
        assertEquals(DebridCredentialCheck.Unreachable, checkDebridCredential { throw DebridServiceException(503, "AUTH_UNAVAILABLE") })
        assertEquals(DebridFailure.PremiumRequired, DebridServiceException(200, "FREE_TRIAL_LIMIT_REACHED").failure)
        assertEquals(DebridCredentialCheck.Unreachable, checkDebridCredential { throw IllegalStateException("offline") })
    }

    @Test fun realDebridIsGivenTimeToSettleButNotForever() = runTest {
        val statuses = ArrayDeque(listOf("queued", "queued", "downloaded"))
        assertEquals("downloaded", realDebridSettledInfo({ statuses.removeFirst() }, ::isRealDebridSettling))
        var requests = 0
        assertEquals("queued", realDebridSettledInfo({ requests++; "queued" }, ::isRealDebridSettling))
        assertEquals(5, requests)
        assertFalse(isRealDebridSettling("downloading"))
        assertTrue(isRealDebridDownloading("downloading"))
    }

    @Test fun torboxNotCachedAnswerIsNotReportedAsAnExpiredLink() {
        fun failure(status: Int, body: String) =
            DebridApiResponse<TorboxEnvelopeDto<TorboxCreateTorrentDataDto>>(status, null, body).toFailureForCreate()
        assertEquals(DirectDebridResolveResult.NotCached, failure(400, """{"detail":"Torrent is not cached."}"""))
        assertEquals(DirectDebridResolveResult.Stale, failure(400, """{"success":false}"""))
        assertEquals(DirectDebridResolveResult.Error, failure(403, ""))
    }

    @Test fun aBriefTorboxOutageDoesNotCancelTheSignIn() {
        fun result(status: Int, body: String) = torboxDeviceAuthorizationTokenResult(
            DebridApiResponse<TorboxEnvelopeDto<TorboxDeviceTokenDto>>(status, null, body),
        )
        assertEquals(DebridDeviceAuthorizationTokenResult.Pending, result(429, """{"error":"RATE_LIMIT_EXCEEDED"}"""))
        assertEquals(DebridDeviceAuthorizationTokenResult.Pending, result(503, ""))
        assertEquals(
            DebridDeviceAuthorizationTokenResult.Expired,
            result(404, """{"error":"ITEM_NOT_FOUND","detail":"The device code you entered is invalid or has expired."}"""),
        )
    }

    @Test fun aRefusedUsenetPlanDoesNotHideTheRestOfTheLibrary() = runTest {
        assertEquals(emptyList(), itemsUnlessPlanRestricted<Int> { throw DebridServiceException(403, "PLAN_RESTRICTED_FEATURE") })
        assertTrue(runCatching { itemsUnlessPlanRestricted<Int> { throw DebridServiceException(500, "DATABASE_ERROR") } }.isFailure)
    }

    @Test fun aSignInCodeIsReusedOnlyBeforeItsExpiry() {
        fun code(expiresAt: String?) = DebridDeviceAuthorization("torbox", "d", "u", "https://a", "https://a", 5, expiresAt)
        val now = 1_798_502_400_000L
        assertFalse(code("2100-01-01T00:00:00Z").hasExpired(now))
        assertTrue(code("2020-01-01T00:00:00Z").hasExpired(now))
        assertTrue(code(null).hasExpired(now))
    }

    @Test fun aRenamedFilmIsPlayedOnlyWhenItIsTheOnlyVideo() {
        fun select(vararg names: String) = TorboxFileSelector().selectFile(
            names.mapIndexed { index, name -> TorboxTorrentFileDto(id = index, name = name, size = 10) },
            StreamClientResolve(filename = "Original.Name.mkv"), null, null,
        )?.id
        assertEquals(1, select("readme.txt", "Renamed.mkv"))
        assertNull(select("Part.One.mkv", "Part.Two.mkv"))
    }
}
