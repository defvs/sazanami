package io.github.defvs.sazanami.api

/**
 * The outcome of an API call: [Ok] with its value, or one of the [Failure]s. Screens show [Failure.message] as it
 * is (the node's own words for [Refused]).
 */
sealed interface ApiResult<out T> {
    /** The node answered with a 2xx status, and the body parsed. */
    data class Ok<out T>(val value: T) : ApiResult<T>

    /** Anything else. */
    sealed interface Failure : ApiResult<Nothing> {
        val message: String
    }

    /** The node answered with an error status: [status] and its `{"error": ...}` text. */
    data class Refused(val status: Int, override val message: String) : Failure

    /** The node is not running (stopped, starting, set up not yet). */
    data class NotRunning(override val message: String) : Failure

    /** The node does not answer, or what answers is not it (its answer proof is wrong). */
    data class Unreachable(override val message: String) : Failure

    /** The answer came but did not parse as the expected type. */
    data class BadAnswer(override val message: String) : Failure

    /** The request was wrong before it was sent (a bad path or method): a bug in the app. */
    data class BadRequest(override val message: String) : Failure
}

val <T> ApiResult<T>.isOk: Boolean get() = this is ApiResult.Ok

fun <T> ApiResult<T>.getOrNull(): T? = (this as? ApiResult.Ok)?.value

fun <T> ApiResult<T>.failureOrNull(): ApiResult.Failure? = this as? ApiResult.Failure

/** The value, or throws [ApiException] with the failure. */
fun <T> ApiResult<T>.getOrThrow(): T = when (this) {
    is ApiResult.Ok -> value
    is ApiResult.Failure -> throw ApiException(this)
}

inline fun <T, R> ApiResult<T>.map(f: (T) -> R): ApiResult<R> = when (this) {
    is ApiResult.Ok -> ApiResult.Ok(f(value))
    is ApiResult.Failure -> this
}

inline fun <T> ApiResult<T>.onOk(f: (T) -> Unit): ApiResult<T> {
    if (this is ApiResult.Ok) f(value)
    return this
}

inline fun <T> ApiResult<T>.onFailure(f: (ApiResult.Failure) -> Unit): ApiResult<T> {
    if (this is ApiResult.Failure) f(this)
    return this
}

/** A [ApiResult.Failure] thrown, for code that prefers exceptions (Coil's fetcher, Media3's data source). */
class ApiException(val failure: ApiResult.Failure) : Exception(failure.message)
