package io.github.defvs.sazanami.api

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.serializer

/** The JSON settings for the API's bodies: unknown fields ignored (the daemon adds fields over time). */
val ApiJson: Json = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    encodeDefaults = true
    coerceInputValues = true
}

/**
 * The node's local API (SPEC §10) for the app's code: suspend functions run on [io], bodies through
 * kotlinx.serialization, outcomes as [ApiResult]. One instance for the app: `AppServices.api`.
 *
 * ```
 * when (val r = api.get<NodeStatus>("/api/status")) {
 *     is ApiResult.Ok -> show(r.value)
 *     is ApiResult.Failure -> showError(r.message)
 * }
 * api.post<JsonObject>("/api/sync")                        // body {}
 * api.post<JobAnswer, DownloadAsk>("/api/download", ask)    // typed body
 * ```
 */
class SznApi(
    private val transport: ApiTransport,
    val json: Json = ApiJson,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    /** A request with its raw answer, whatever its status (failures are only "no answer"). */
    suspend fun raw(method: String, path: String, body: String? = null, limit: Long = 0): ApiResult<RawAnswer> =
        withContext(io) {
            try {
                ApiResult.Ok(transport.send(method, path, body, limit))
            } catch (e: TransportException) {
                e.failure
            }
        }

    /** `GET path`, the body as bytes (pictures, blobs): [ApiResult.Refused] for an error status. */
    suspend fun bytes(path: String, limit: Long = 0): ApiResult<RawAnswer> = when (val r = raw("GET", path, null, limit)) {
        is ApiResult.Ok -> if (r.value.isSuccess) r else refused(r.value)
        is ApiResult.Failure -> r
    }

    /** `GET path`, the body parsed as [T] (a [JsonObject] for untyped access). */
    suspend inline fun <reified T> get(path: String): ApiResult<T> = call("GET", path, null, serializer<T>())

    /** `POST path` with the body `{}`, the answer parsed as [T]. */
    suspend inline fun <reified T> post(path: String): ApiResult<T> = call("POST", path, null, serializer<T>())

    /** `POST path` with [body] as JSON, the answer parsed as [T]. */
    suspend inline fun <reified T, reified B> post(path: String, body: B): ApiResult<T> =
        call("POST", path, json.encodeToString(serializer<B>(), body), serializer<T>())

    /** `GET /api/status`. */
    suspend fun status(): ApiResult<NodeStatus> = call("GET", "/api/status", null, NodeStatus.serializer())

    /** The request, its answer parsed with [answer] when the status is 2xx. */
    suspend fun <T> call(method: String, path: String, body: String?, answer: KSerializer<T>): ApiResult<T> =
        when (val r = raw(method, path, body)) {
            is ApiResult.Failure -> r
            is ApiResult.Ok -> {
                val a = r.value
                if (!a.isSuccess) {
                    refused(a)
                } else {
                    withContext(io) {
                        try {
                            ApiResult.Ok(json.decodeFromString(answer, a.body.decodeToString()))
                        } catch (e: SerializationException) {
                            ApiResult.BadAnswer("$path: ${e.message}")
                        } catch (e: IllegalArgumentException) {
                            ApiResult.BadAnswer("$path: ${e.message}")
                        }
                    }
                }
            }
        }

    /** An error status: the node's `{"error": ...}`, else the status alone. */
    private fun refused(a: RawAnswer): ApiResult.Refused {
        val text = try {
            json.parseToJsonElement(a.body.decodeToString()).jsonObject["error"]?.jsonPrimitive?.contentOrNull
        } catch (_: Exception) {
            null
        }
        return ApiResult.Refused(a.status, text ?: "HTTP ${a.status}")
    }
}
