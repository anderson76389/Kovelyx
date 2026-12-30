package com.kovelyx.tv.core.auth

import java.io.IOException

/** Result of comparing the saved session with the account server. */
internal enum class TvSessionCheck {
    VERIFIED,

    /** The server answered and refuses this session: the TV must sign in again. */
    REJECTED,

    /** Nothing reliable was learned: outage, quota, captive portal or no connection. */
    UNREACHABLE,
}

/** The account server could not answer. This never means that a credential was refused. */
internal class CloudUnavailableException(message: String) : IOException(message)

internal fun isTransientCloudStatus(status: Int): Boolean =
    status == 408 || status == 429 || status >= 500

/** Only a 401 or another identity from the account server may end a session. */
internal fun classifyTvSessionCheck(status: Int, expectedId: String, actualId: String?): TvSessionCheck = when {
    status == 401 -> TvSessionCheck.REJECTED
    status != 200 || actualId.isNullOrBlank() -> TvSessionCheck.UNREACHABLE
    actualId == expectedId -> TvSessionCheck.VERIFIED
    else -> TvSessionCheck.REJECTED
}

/** 15 s, 30 s, 1 min, 2 min, then every 5 minutes while the server stays unreachable. */
internal fun tvSessionRecheckDelayMs(attempt: Int): Long =
    (15_000L shl attempt.coerceIn(0, 5)).coerceAtMost(300_000L)
