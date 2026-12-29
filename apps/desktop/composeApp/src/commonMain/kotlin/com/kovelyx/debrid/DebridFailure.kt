package com.kovelyx.debrid

enum class DebridFailure { KeyRejected, PremiumRequired, Unavailable }

/** Error answered by the service itself. [code] is its public error code, never a URL or a credential. */
class DebridServiceException(
    val status: Int,
    val code: String,
    detail: String? = null,
) : IllegalStateException(detail?.takeIf { it.isNotBlank() } ?: code.ifBlank { "HTTP $status" }) {
    val failure: DebridFailure
        get() {
            val normalized = code.uppercase()
            return when {
                "PREMIUM" in normalized || normalized.startsWith("PLAN_RESTRICTED") -> DebridFailure.PremiumRequired
                normalized.startsWith("AUTH_") || normalized in rejectedCodes || status == 401 || status == 403 -> DebridFailure.KeyRejected
                else -> DebridFailure.Unavailable
            }
        }

    private companion object {
        val rejectedCodes = setOf("BAD_TOKEN", "NO_AUTH", "PERMISSION_DENIED", "ACCOUNT_LOCKED", "ACCOUNT_NOT_ACTIVATED")
    }
}

/** A network failure or an unreadable answer says nothing about the key: only the service can reject it. */
fun Throwable.debridFailure(): DebridFailure =
    (this as? DebridServiceException)?.failure ?: DebridFailure.Unavailable
