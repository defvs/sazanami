package io.github.defvs.sazanami.api

/** A raw answer of the node: status, headers (names in lower case) and body bytes. */
class RawAnswer(val status: Int, val headers: Map<String, String>, val body: ByteArray) {
    val isSuccess: Boolean get() = status in 200..299
    val contentType: String? get() = headers["content-type"]
}

/**
 * Sends one request to the node and blocks until the answer is read. The app's transport is the native client
 * (signed with the node's token, the answer's proof checked: SPEC §10); tests use a fake.
 */
fun interface ApiTransport {
    /**
     * `method` `GET` (no body) or `POST` (JSON text, `{}` when null); `path` with its query; `limit` caps the body
     * read (0: no cap the app would reach). Throws [TransportException] when there is no answer.
     */
    fun send(method: String, path: String, body: String?, limit: Long): RawAnswer
}

/** Why there is no answer: maps onto the [ApiResult.Failure]s that are not the node's own. */
class TransportException(val failure: ApiResult.Failure) : Exception(failure.message)
