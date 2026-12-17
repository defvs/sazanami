package io.github.defvs.sazanami.player

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.datasource.DataSpec
import androidx.media3.exoplayer.source.LoadEventInfo
import androidx.media3.exoplayer.source.MediaLoadData
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.RawAnswer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.ByteArrayOutputStream
import java.io.IOException

/** The node's play route as SPEC §10 describes it, for one track. */
private class FakeNode(val file: ByteArray, var arrived: Int = file.size) {
    var known = true
    var status: Int? = null
    var error = ""
    val asked = mutableListOf<String>()

    fun get(path: String, limit: Long): ApiResult<RawAnswer> {
        asked += path
        status?.let { return ApiResult.Ok(RawAnswer(it, emptyMap(), """{"error":"$error"}""".toByteArray())) }
        if (!known) return ApiResult.Ok(RawAnswer(404, emptyMap(), """{"error":"not found"}""".toByteArray()))
        if (path.endsWith("/state")) {
            val body = """{"held":false,"size":${file.size},"ready":$arrived,"state":"arriving"}"""
            return ApiResult.Ok(RawAnswer(200, emptyMap(), body.toByteArray()))
        }
        val q = Uri.parse("szn://x$path")
        val offset = q.getQueryParameter("offset")!!.toLong()
        val len = q.getQueryParameter("len")!!.toLong()
        assertTrue("len $len over 4 MiB", len <= 4L shl 20)
        assertTrue("limit $limit under len $len", limit >= len)
        if (offset >= file.size) return ApiResult.Ok(RawAnswer(416, emptyMap(), ByteArray(0)))
        if (offset >= arrived) return ApiResult.Ok(RawAnswer(204, emptyMap(), ByteArray(0)))
        val end = minOf(offset + len, arrived.toLong()).toInt()
        val headers = mapOf("content-range" to "bytes $offset-${end - 1}/${file.size}", "content-type" to "audio/wav")
        return ApiResult.Ok(RawAnswer(200, headers, file.copyOfRange(offset.toInt(), end)))
    }
}

/** Time that moves only when the source waits; [onSleep] runs at each wait. */
private class FakeClock(val onSleep: (FakeClock) -> Unit = {}) : PlayDataSource.Clock {
    var now = 0L
    var sleeps = 0

    override fun nowMs() = now

    override fun sleep(ms: Long) {
        now += ms
        sleeps++
        onSleep(this)
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class PlayDataSourceTest {
    private val id = "ab".repeat(32)
    private val uri = PlayUri.of(id)

    private fun file(size: Int) = ByteArray(size) { (it * 31 + it / 7).toByte() }

    private fun readAll(source: PlayDataSource, spec: DataSpec): ByteArray {
        val length = source.open(spec)
        val out = ByteArrayOutputStream()
        val buf = ByteArray(100_000)
        while (true) {
            val n = source.read(buf, 0, buf.size)
            if (n == C.RESULT_END_OF_INPUT) break
            out.write(buf, 0, n)
        }
        source.close()
        if (length != C.LENGTH_UNSET.toLong()) assertEquals(length, out.size().toLong())
        return out.toByteArray()
    }

    @Test
    fun readsAWholeTrackAWindowAtATime() {
        val f = file(3 * (1 shl 20) + 12345)
        val node = FakeNode(f)
        val source = PlayDataSource(node::get, null, FakeClock())
        assertArrayEquals(f, readAll(source, DataSpec(uri)))
        // The first window is small (quick start), the next ones 1 MiB.
        assertTrue(node.asked.first().endsWith("offset=0&len=${PlayDataSource.FIRST_WINDOW}"))
        assertTrue(node.asked.all { it.startsWith("/api/play/$id?") })
        // The size comes with the first answer: no request past the end.
        assertEquals(1 + 3, node.asked.size)
    }

    @Test
    fun readsFromAPositionAndForALength() {
        val f = file(500_000)
        val source = PlayDataSource(FakeNode(f)::get, null, FakeClock())
        assertArrayEquals(f.copyOfRange(300_000, 500_000), readAll(source, DataSpec(uri, 300_000, C.LENGTH_UNSET.toLong())))
        assertArrayEquals(f.copyOfRange(1000, 1100), readAll(source, DataSpec(uri, 1000, 100)))
    }

    @Test
    fun anOpenAtTheEndGivesNothing() {
        val f = file(1000)
        val source = PlayDataSource(FakeNode(f)::get, null, FakeClock())
        assertEquals(0, readAll(source, DataSpec(uri, 1000, C.LENGTH_UNSET.toLong())).size)
    }

    @Test
    fun aTrackArrivingIsReadAsItArrives() {
        val f = file(400_000)
        val node = FakeNode(f, arrived = 1000)
        // Each wait, 50 000 more bytes arrive.
        val clock = FakeClock { node.arrived = minOf(f.size, node.arrived + 50_000) }
        val source = PlayDataSource(node::get, null, clock)
        assertArrayEquals(f, readAll(source, DataSpec(uri)))
        assertTrue(clock.sleeps > 0)
        assertTrue(node.asked.any { it.contains("offset=1000&") })
    }

    @Test
    fun aTrackNotKnownIsAskedForThenRead() {
        val f = file(10_000)
        val node = FakeNode(f).apply { known = false }
        var requested = 0
        val previews = PreviewRequester { pcm ->
            assertEquals(id, pcm)
            requested++
            node.known = true
            null
        }
        val source = PlayDataSource(node::get, previews, FakeClock())
        assertArrayEquals(f, readAll(source, DataSpec(uri)))
        assertEquals(1, requested)
    }

    @Test
    fun aTrackNoOneHasFailsForGood() {
        val node = FakeNode(file(10)).apply { known = false }
        val source = PlayDataSource(node::get, { null }, FakeClock())
        val e = expect { source.open(DataSpec(uri)) }
        assertEquals(PlayDataSource.NOT_HERE, e.message)
        assertTrue(e.permanent)
    }

    @Test
    fun aRefusedPreviewIsTheError() {
        val node = FakeNode(file(10)).apply { known = false }
        val source = PlayDataSource(node::get, { "No record holds this track." }, FakeClock())
        val e = expect { source.open(DataSpec(uri)) }
        assertEquals("No record holds this track.", e.message)
        assertTrue(e.permanent)
    }

    @Test
    fun aFailedPreviewIsTheNodesWords() {
        val node = FakeNode(file(10)).apply {
            status = 502
            error = "the peer's audio does not match"
        }
        val e = expect { PlayDataSource(node::get, null, FakeClock()).open(DataSpec(uri)) }
        assertEquals("the peer's audio does not match", e.message)
        assertTrue(e.permanent)
    }

    @Test
    fun aNodeNotRunningIsWaitedForThenGivenUp() {
        val clock = FakeClock()
        val source = PlayDataSource({ _, _ -> ApiResult.NotRunning("The node is not running.") }, null, clock)
        val e = expect { source.open(DataSpec(uri)) }
        assertEquals("The node is not running.", e.message)
        assertTrue(!e.permanent)
        assertTrue(clock.now > PlayDataSource.UNREACHABLE_GIVE_UP_MS)
    }

    @Test
    fun aWrongRangeIsAnError() {
        val f = file(1000)
        val bad = PlayHttp { _, _ ->
            ApiResult.Ok(RawAnswer(200, mapOf("content-range" to "bytes 10-19/1000"), f.copyOfRange(10, 20)))
        }
        expect { PlayDataSource(bad, null, FakeClock()).open(DataSpec(uri)) }
    }

    @Test
    fun notATrackUriIsRefused() {
        val e = expect { PlayDataSource(FakeNode(file(1))::get, null, FakeClock()).open(DataSpec(Uri.parse("szn://play/xyz"))) }
        assertTrue(e.permanent)
    }

    @Test
    fun permanentErrorsAreNotRetried() {
        val policy = PlayLoadErrors()
        fun delay(e: IOException) = policy.getRetryDelayMsFor(
            LoadErrorHandlingPolicy.LoadErrorInfo(
                LoadEventInfo(0, DataSpec(uri), 0),
                MediaLoadData(C.DATA_TYPE_MEDIA),
                e,
                1,
            ),
        )
        assertEquals(C.TIME_UNSET, delay(PlayException("gone", permanent = true)))
        assertEquals(C.TIME_UNSET, delay(IOException("wrapped", PlayException("gone", permanent = true))))
        assertNotEquals(C.TIME_UNSET, delay(PlayException("busy", permanent = false)))
    }

    @Test
    fun contentRangesParse() {
        assertEquals(ContentRange(0, 99, 1000), ContentRange.parse("bytes 0-99/1000"))
        assertEquals(null, ContentRange.parse("bytes 0-99/*"))
        assertEquals(null, ContentRange.parse("bytes 100-99/1000"))
        assertEquals(null, ContentRange.parse("bytes 0-1000/1000"))
        assertEquals(null, ContentRange.parse(null))
    }

    @Test
    fun trackUris() {
        assertEquals(id, PlayUri.pcmId(PlayUri.of(id)))
        assertEquals(null, PlayUri.pcmId(Uri.parse("https://play/$id")))
        assertEquals(null, PlayUri.pcmId(PlayUri.of("AB".repeat(32))))
    }

    private fun expect(f: () -> Unit): PlayException {
        try {
            f()
        } catch (e: PlayException) {
            assertEquals(PlaybackException.ERROR_CODE_IO_UNSPECIFIED, e.reason)
            return e
        }
        fail("no PlayException")
        throw AssertionError()
    }
}
