package com.kovelyx.app.core.cloud

/** Result of comparing the saved session with the account server. */
internal enum class SessionCheck {
    Verified,

    /** The server answered and refuses this session: the device must sign in again. */
    Rejected,

    /** Nothing reliable was learned: outage, quota, captive portal or no connection. */
    Unreachable,
}

/** The account server could not answer. This never means that a credential was refused. */
internal class CloudUnavailableException(message: String?, cause: Throwable? = null) :
    IllegalStateException(message, cause)

internal fun isTransientCloudStatus(status: Int): Boolean =
    status == 408 || status == 429 || status >= 500

/**
 * Only the account server may end a session. Kovelyx answers 401 for a refused
 * session; other errors come from the network, a proxy or an exhausted quota.
 */
internal fun classifySessionCheck(
    status: Int,
    expectedId: String,
    expectedEmail: String,
    actualId: String?,
    actualEmail: String?,
): SessionCheck = when {
    status == 401 -> SessionCheck.Rejected
    status != 200 || actualId.isNullOrBlank() || actualEmail.isNullOrBlank() -> SessionCheck.Unreachable
    actualId == expectedId && actualEmail == expectedEmail -> SessionCheck.Verified
    else -> SessionCheck.Rejected
}

/** 15 s, 30 s, 1 min, 2 min, then every 5 minutes while the server stays unreachable. */
internal fun sessionRecheckDelayMs(attempt: Int): Long =
    (15_000L shl attempt.coerceIn(0, 5)).coerceAtMost(300_000L)
