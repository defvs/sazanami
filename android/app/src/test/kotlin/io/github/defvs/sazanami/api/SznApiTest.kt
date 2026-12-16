package io.github.defvs.sazanami.api

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SznApiTest {
    private class Sent(val method: String, val path: String, val body: String?, val limit: Long)

    private fun api(answer: (Sent) -> RawAnswer): Pair<SznApi, MutableList<Sent>> {
        val sent = mutableListOf<Sent>()
        val t = ApiTransport { m, p, b, l -> Sent(m, p, b, l).also(sent::add).let(answer) }
        return SznApi(t, io = Dispatchers.Unconfined) to sent
    }

    private fun json(status: Int, text: String) =
        RawAnswer(status, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    @Test
    fun statusParsesAndIgnoresUnknownFields() = runTest {
        val (api, sent) = api {
            json(200, """{"identity":"szn1abc","fp":"ab cd","new_field":[1,2],"net":{"running":true,"connected":3,"peer_id":"12D3"}}""")
        }
        val r = api.status()
        assertTrue(r is ApiResult.Ok)
        val s = r.getOrThrow()
        assertEquals("szn1abc", s.identity)
        assertEquals(3, s.net?.connected)
        assertEquals("12D3", s.net?.peerId)
        assertEquals("GET", sent.single().method)
        assertEquals("/api/status", sent.single().path)
        assertEquals(null, sent.single().body)
    }

    @Serializable
    data class Ask(val path: String, val shared: Boolean = true)

    @Test
    fun postEncodesTheBody() = runTest {
        val (api, sent) = api { json(200, """{"ok":true}""") }
        val r = api.post<JsonObject, Ask>("/api/library/add", Ask("/music"))
        assertEquals("true", r.getOrThrow()["ok"]!!.jsonPrimitive.content)
        assertEquals("POST", sent.single().method)
        assertEquals("""{"path":"/music","shared":true}""", sent.single().body)
    }

    @Test
    fun postWithoutBodySendsNull() = runTest {
        val (api, sent) = api { json(200, "{}") }
        api.post<JsonObject>("/api/sync")
        assertEquals(null, sent.single().body)
    }

    @Test
    fun anErrorStatusGivesTheNodesMessage() = runTest {
        val (api, _) = api { json(409, """{"error":"Already following."}""") }
        assertEquals(ApiResult.Refused(409, "Already following."), api.get<JsonObject>("/api/follow"))
    }

    @Test
    fun anErrorStatusWithoutJsonGivesTheStatus() = runTest {
        val (api, _) = api { RawAnswer(502, emptyMap(), "gateway".encodeToByteArray()) }
        assertEquals(ApiResult.Refused(502, "HTTP 502"), api.get<JsonObject>("/api/x"))
    }

    @Test
    fun aBadBodyIsABadAnswer() = runTest {
        val (api, _) = api { json(200, "not json") }
        assertTrue(api.status() is ApiResult.BadAnswer)
    }

    @Test
    fun noAnswerKeepsItsKind() = runTest {
        val (api, _) = api { throw TransportException(ApiResult.NotRunning("The node is not running.")) }
        assertEquals(ApiResult.NotRunning("The node is not running."), api.status())
    }

    @Test
    fun bytesPassTheLimitAndKeepTheBody() = runTest {
        val png = byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte())
        val (api, sent) = api { RawAnswer(200, mapOf("content-type" to "image/png"), png) }
        val a = api.bytes(ApiImage("ff").path, MAX_PICTURE_BYTES).getOrThrow()
        assertArrayEquals(png, a.body)
        assertEquals("image/png", a.contentType)
        assertEquals("/api/image/ff", sent.single().path)
        assertEquals(MAX_PICTURE_BYTES, sent.single().limit)
    }

    @Test
    fun bytesWithAnErrorStatusAreRefused() = runTest {
        val (api, _) = api { RawAnswer(415, emptyMap(), ByteArray(0)) }
        assertEquals(415, (api.bytes("/api/image/ff") as ApiResult.Refused).status)
    }

    @Test
    fun resultHelpers() {
        val ok: ApiResult<Int> = ApiResult.Ok(2)
        assertEquals(4, ok.map { it * 2 }.getOrNull())
        val no: ApiResult<Int> = ApiResult.Unreachable("gone")
        assertEquals(null, no.map { it * 2 }.getOrNull())
        assertEquals("gone", no.failureOrNull()?.message)
        val e = runCatching { no.getOrThrow() }.exceptionOrNull()
        assertTrue(e is ApiException && e.failure == no)
    }
}
