package io.github.defvs.sazanami.player

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.datasource.DataSpec
import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.RawAnswer
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Ignore
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.ByteArrayOutputStream

/** Time that moves only when the source waits, or when a test moves it. */
private class HuntDlClock : PlayDataSource.Clock {
    var now = 0L

    override fun nowMs() = now

    override fun sleep(ms: Long) {
        now += ms
    }
}

/** The node's play route for one track (SPEC §10): not running until [upAt], 404 while not [known]. */
private class HuntDlNode(val file: ByteArray, val clock: HuntDlClock) {
    var known = true
    var upAt = 0L

    fun get(path: String, limit: Long): ApiResult<RawAnswer> {
        if (clock.now < upAt) return ApiResult.NotRunning("The node is starting.")
        if (!known) return ApiResult.Ok(RawAnswer(404, emptyMap(), """{"error":"not found"}""".toByteArray()))
        val q = Uri.parse("szn://x$path")
        val offset = q.getQueryParameter("offset")!!.toLong()
        val len = q.getQueryParameter("len")!!.toLong()
        if (offset >= file.size) return ApiResult.Ok(RawAnswer(416, emptyMap(), ByteArray(0)))
        val end = minOf(offset + len, file.size.toLong()).toInt()
        val headers = mapOf("content-range" to "bytes $offset-${end - 1}/${file.size}", "content-type" to "audio/wav")
        return ApiResult.Ok(RawAnswer(200, headers, file.copyOfRange(offset.toInt(), end)))
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntDlPlayTest {
    private val id = "cd".repeat(32)
    private val uri = PlayUri.of(id)

    private fun file(size: Int) = ByteArray(size) { (it * 13 + it / 5).toByte() }

    private fun readTo(source: PlayDataSource, out: ByteArrayOutputStream, upTo: Long) {
        val buf = ByteArray(64 * 1024)
        while (out.size() < upTo) {
            val n = source.read(buf, 0, buf.size)
            if (n == C.RESULT_END_OF_INPUT) break
            out.write(buf, 0, n)
        }
    }

    /**
     * APPS-9. The loader keeps the source open while the player is paused with a full buffer. Paused in the background
     * for over a minute, the node stops (the playback hold lets go after 60 s, then 5 s of grace); on resume it starts
     * again without the preview. The source asks for the preview again, which works, then fails the track at once
     * ("No peer has this track."), because the 10 s grace is counted from the open, minutes earlier.
     */
    @Test
    @Ignore("hunt: APPS-9")
    fun hunt_APPS9_aPreviewDroppedDuringALongPauseIsAskedAgainAndRead() {
        val f = file(3 * (1 shl 20))
        val clock = HuntDlClock()
        val node = HuntDlNode(f, clock)
        var asked = 0
        val previews = PreviewRequester {
            asked++
            node.known = true
            null
        }
        val source = PlayDataSource(node::get, previews, clock)
        val out = ByteArrayOutputStream()
        assertEquals(f.size.toLong(), source.open(DataSpec(uri)))
        readTo(source, out, PlayDataSource.FIRST_WINDOW)
        // Paused 3 minutes: the node stopped, then started again without its previews.
        clock.now += 180_000
        node.known = false
        readTo(source, out, Long.MAX_VALUE)
        source.close()
        assertEquals(1, asked)
        assertArrayEquals(f, out.toByteArray())
    }

    /**
     * APPS-9, at a cold start (the queue resumed from the notification, or play pressed as the app opens): the node takes
     * a little over 8 s to answer. Its first answer is a 404 (previews do not survive a start); the preview asked then
     * works, but the source fails the track at once, the 10 s being already spent waiting for the node.
     */
    @Test
    @Ignore("hunt: APPS-9")
    fun hunt_APPS9_aTrackOpenedWhileTheNodeStartsIsReadOnceItsPreviewIsAsked() {
        val f = file(600_000)
        val clock = HuntDlClock()
        val node = HuntDlNode(f, clock)
        node.upAt = 8_000
        node.known = false
        val previews = PreviewRequester {
            node.known = true
            null
        }
        val source = PlayDataSource(node::get, previews, clock)
        val out = ByteArrayOutputStream()
        assertEquals(f.size.toLong(), source.open(DataSpec(uri)))
        readTo(source, out, Long.MAX_VALUE)
        source.close()
        assertArrayEquals(f, out.toByteArray())
    }

    private fun t(c: Char, release: String) = PlayerTrack(pcmId = c.toString().repeat(64), release = PlayerRelease(release))

    /**
     * APPS-27. ExoPlayer preloads the next item once the current one is fully loaded. The next item, of another release
     * and not previewed yet, gets a 404 and asks for its preview with `replace: true`, which removes the preview of the
     * track still playing; a seek back in it then fetches it again from the start.
     */
    @Test
    @Ignore("hunt: APPS-27")
    fun hunt_APPS27_preloadingTheNextReleaseKeepsThePlayingTracksPreview() {
        val a1 = t('1', "A")
        val b1 = t('2', "B")
        val bodies = mutableListOf<JsonObject>()
        val previews = Previews { path, body ->
            if (path == "/api/preview") bodies += ApiJson.parseToJsonElement(body).jsonObject
            ApiResult.Ok(RawAnswer(200, emptyMap(), """{"tracks":[]}""".toByteArray()))
        }
        previews.setOrder(listOf(a1, b1))
        // a1 plays: the service asks for its preview.
        previews.ensure(a1.pcmId)
        // The loader preloads b1 while a1 still plays: a 404, so the source asks for it.
        previews.request(b1.pcmId)
        assertEquals(2, bodies.size)
        assertFalse("the preload removed the playing track's preview", bodies[1]["replace"]!!.jsonPrimitive.boolean)
    }
}
