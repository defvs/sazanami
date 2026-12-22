package io.github.defvs.sazanami.player

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSourceException
import androidx.media3.datasource.DataSpec
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.RawAnswer
import java.io.InterruptedIOException
import java.io.IOException
import kotlin.math.min

/**
 * A blocking `GET` to the node for a loader thread: the answer whatever its status, or why there is none. The app's
 * one goes through the signed client (`SznApi.raw`); tests give a fake.
 */
fun interface PlayHttp {
    fun get(path: String, limit: Long): ApiResult<RawAnswer>
}

/** Why a track cannot be read. [permanent]: asking again will not help (the player does not retry). */
@OptIn(UnstableApi::class)
class PlayException(message: String, val permanent: Boolean, reason: Int = PlaybackException.ERROR_CODE_IO_UNSPECIFIED) :
    DataSourceException(message, null, reason)

/** The tracks' URIs: `szn://play/<pcm_id>`. */
object PlayUri {
    const val SCHEME = "szn"
    private const val HOST = "play"

    fun of(pcmId: String): Uri = Uri.Builder().scheme(SCHEME).authority(HOST).appendPath(pcmId).build()

    fun pcmId(uri: Uri): String? =
        uri.takeIf { it.scheme == SCHEME && it.authority == HOST }?.lastPathSegment?.takeIf { isTrackId(it) }

    fun isTrackId(s: String): Boolean = s.length == 64 && s.all { it in '0'..'9' || it in 'a'..'f' }
}

/**
 * A track's WAV file read from the node's `GET /api/play/{pcm_id}?offset=&len=` (SPEC §10, Playing), for ExoPlayer.
 *
 * The route is not HTTP ranges: it always answers 200 with `Content-Range` (the file's size), at most 4 MiB a time,
 * and for a track still arriving only what has arrived (at least 1 byte), or 204 after waiting 5 s. So the stock
 * HTTP source cannot read it (it would take the first answer for the whole file and skip bytes again after a seek).
 * This source asks a window at a time from where the extractor reads: the first answer gives the size, later ones
 * follow the reader; a 204 is asked again until bytes come (the player shows buffering meanwhile).
 *
 * A track the node neither holds nor fetches (404) is handed to [previews] (a preview that expired while paused or
 * went with a node restart, a track opened before its preview was asked for) and asked again for a while before
 * failing: once per wait, a wait being the 404s between two answers with bytes (or a 204, the track on its way).
 */
@OptIn(UnstableApi::class)
class PlayDataSource(
    private val http: PlayHttp,
    private val previews: PreviewRequester?,
    private val clock: Clock = Clock.System,
) : BaseDataSource(/* isNetwork= */ true) {

    /** Time and waiting, replaceable in tests. */
    interface Clock {
        fun nowMs(): Long

        /** Waits [ms]; throws [InterruptedIOException] when the loader cancels (interrupts) the read. */
        fun sleep(ms: Long)

        object System : Clock {
            override fun nowMs(): Long = android.os.SystemClock.elapsedRealtime()

            override fun sleep(ms: Long) {
                try {
                    Thread.sleep(ms)
                } catch (e: InterruptedException) {
                    Thread.currentThread().interrupt()
                    throw InterruptedIOException("cancelled").apply { initCause(e) }
                }
            }
        }
    }

    private var uri: Uri? = null
    private var pcmId: String = ""
    private var opened = false

    /** The next byte to give. */
    private var position = 0L

    /** Where reading stops (exclusive): the file's size, or the end the reader asked for. */
    private var end = 0L

    /** The bytes fetched and not given yet: [window] from [windowAt]. */
    private var window: ByteArray = EMPTY
    private var windowAt = 0L

    /** When the current wait for a track not known (404) began, or 0: the grace runs from there. */
    private var notKnownSince = 0L

    /** The preview was asked for in the current wait. */
    private var previewAsked = false

    override fun open(dataSpec: DataSpec): Long {
        uri = dataSpec.uri
        pcmId = PlayUri.pcmId(dataSpec.uri)
            ?: throw PlayException("Not a track: ${dataSpec.uri}", permanent = true)
        transferInitializing(dataSpec)
        notKnownSince = 0L
        previewAsked = false
        position = dataSpec.position
        window = EMPTY
        windowAt = position

        val size = when (val first = fetch(position, FIRST_WINDOW)) {
            is Fetched.Bytes -> {
                window = first.bytes
                windowAt = position
                first.size
            }
            Fetched.PastEnd -> sizeFromState()
        }
        if (position > size) {
            throw PlayException(
                "Position $position is past the end of the track ($size bytes).",
                permanent = true,
                reason = PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE,
            )
        }
        end = if (dataSpec.length != C.LENGTH_UNSET.toLong()) min(size, position + dataSpec.length) else size
        opened = true
        transferStarted(dataSpec)
        return end - position
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        if (position >= end) return C.RESULT_END_OF_INPUT
        var have = windowAt + window.size - position
        if (position < windowAt || have <= 0) {
            when (val got = fetch(position, min(NEXT_WINDOW, end - position))) {
                is Fetched.Bytes -> {
                    window = got.bytes
                    windowAt = position
                    if (got.size < end) end = got.size
                }
                Fetched.PastEnd -> {
                    end = position
                    return C.RESULT_END_OF_INPUT
                }
            }
            have = window.size.toLong()
        }
        val n = minOf(length.toLong(), have, end - position).toInt()
        System.arraycopy(window, (position - windowAt).toInt(), buffer, offset, n)
        position += n
        bytesTransferred(n)
        return n
    }

    override fun getUri(): Uri? = uri

    override fun close() {
        window = EMPTY
        uri = null
        if (opened) {
            opened = false
            transferEnded()
        }
    }

    private sealed interface Fetched {
        /** [bytes] from the offset asked; [size]: the WAV file's size. */
        class Bytes(val bytes: ByteArray, val size: Long) : Fetched

        /** The offset is at or past the end of the file (416). */
        data object PastEnd : Fetched
    }

    /** `[offset, offset + len)`, or the part of it that has arrived (at least 1 byte); waits while none has. */
    private fun fetch(offset: Long, len: Long): Fetched {
        var unreachableSince = 0L
        var tries = 0
        while (true) {
            checkCancelled()
            val started = clock.nowMs()
            when (val r = http.get("/api/play/$pcmId?offset=$offset&len=$len", len + 4096)) {
                is ApiResult.Ok -> {
                    unreachableSince = 0
                    val a = r.value
                    // The node has the track or fetches it: a later 404 is a new wait (its preview gone again).
                    if (a.status == 200 || a.status == 204) {
                        notKnownSince = 0L
                        previewAsked = false
                    }
                    when (a.status) {
                        200 -> return bytes(a, offset)
                        // Nothing from `offset` on has arrived: the node waited 5 s. Ask again (a node that answers
                        // at once is not asked again at once).
                        204 -> if (clock.nowMs() - started < 500) clock.sleep(500)
                        416 -> return Fetched.PastEnd
                        404 -> notKnown()
                        else -> throw PlayException(refusal(a), permanent = a.status in 400..499 || a.status == 502)
                    }
                }
                is ApiResult.NotRunning, is ApiResult.Unreachable -> {
                    // The node starts, restarts, or is busy: wait for it a while.
                    val now = clock.nowMs()
                    if (unreachableSince == 0L) unreachableSince = now
                    if (now - unreachableSince > UNREACHABLE_GIVE_UP_MS) {
                        throw PlayException(r.message, permanent = false)
                    }
                    clock.sleep(min(250L shl min(tries, 4), 4000))
                    tries++
                }
                is ApiResult.Refused, is ApiResult.BadAnswer, is ApiResult.BadRequest ->
                    throw PlayException((r as ApiResult.Failure).message, permanent = true)
            }
        }
    }

    /** A 404: the node neither holds the track nor fetches it (yet). The grace runs from the preview asked. */
    private fun notKnown() {
        if (notKnownSince == 0L) notKnownSince = clock.nowMs()
        if (!previewAsked && previews != null) {
            previewAsked = true
            previews.request(pcmId)?.let { throw PlayException(it, permanent = true) }
            notKnownSince = clock.nowMs()
        }
        if (clock.nowMs() - notKnownSince > NOT_KNOWN_GRACE_MS) {
            throw PlayException(NOT_HERE, permanent = true)
        }
        clock.sleep(500)
    }

    /** The size of the file when the first offset asked is past its end (416 has no Content-Range). */
    private fun sizeFromState(): Long {
        val r = http.get("/api/play/$pcmId/state", 1 shl 16)
        val a = (r as? ApiResult.Ok)?.value?.takeIf { it.isSuccess }
            ?: throw PlayException("The track's size is not known.", permanent = false)
        return TrackArrival.parse(a.body)?.size ?: throw PlayException("The track's size is not known.", false)
    }

    private fun bytes(a: RawAnswer, offset: Long): Fetched.Bytes {
        val range = ContentRange.parse(a.headers["content-range"])
            ?: throw PlayException("The node's answer has no Content-Range.", permanent = false)
        if (range.first != offset || a.body.isEmpty() || range.last - range.first + 1 != a.body.size.toLong()) {
            throw PlayException("The node answered bytes ${range.first}-${range.last} for $offset.", permanent = false)
        }
        return Fetched.Bytes(a.body, range.size)
    }

    private fun refusal(a: RawAnswer): String {
        val text = a.body.decodeToString()
        return Regex(""""error"\s*:\s*"((?:[^"\\]|\\.)*)"""").find(text)?.groupValues?.get(1)
            ?.replace("\\\"", "\"")?.replace("\\\\", "\\")
            ?: "The node refused the track (HTTP ${a.status})."
    }

    private fun checkCancelled() {
        if (Thread.currentThread().isInterrupted) throw InterruptedIOException("cancelled")
    }

    /** Makes [PlayDataSource]s. */
    class Factory(private val http: PlayHttp, private val previews: PreviewRequester?) : DataSource.Factory {
        override fun createDataSource(): DataSource = PlayDataSource(http, previews)
    }

    companion object {
        private val EMPTY = ByteArray(0)

        /** The first request: the header and the first seconds, quickly. */
        const val FIRST_WINDOW: Long = 256L shl 10

        /** Later requests (the node decodes a piece of 1 MiB of PCM at a time). */
        const val NEXT_WINDOW: Long = 1L shl 20

        /** How long a track the node does not know may take to appear (its preview just asked for). */
        const val NOT_KNOWN_GRACE_MS: Long = 10_000

        /** How long the node may be unreachable (not running, restarting) before the read fails. */
        const val UNREACHABLE_GIVE_UP_MS: Long = 30_000

        const val NOT_HERE = "No peer has this track."
    }
}

/** Asks the node to fetch a track it does not have (a preview). Returns an error to show, or null. Blocking. */
fun interface PreviewRequester {
    fun request(pcmId: String): String?
}

/** `Content-Range: bytes <first>-<last>/<size>`. */
data class ContentRange(val first: Long, val last: Long, val size: Long) {
    companion object {
        private val RE = Regex("""^\s*bytes\s+(\d+)-(\d+)/(\d+)\s*$""")

        fun parse(header: String?): ContentRange? {
            val m = header?.let { RE.matchEntire(it) } ?: return null
            val (a, b, c) = m.destructured
            val r = ContentRange(a.toLongOrNull() ?: return null, b.toLongOrNull() ?: return null, c.toLongOrNull() ?: return null)
            return r.takeIf { it.first <= it.last && it.last < it.size }
        }
    }
}

/** The player does not retry a track that cannot be read for good (a failed preview, a track no one has). */
@OptIn(UnstableApi::class)
class PlayLoadErrors : DefaultLoadErrorHandlingPolicy() {
    override fun getRetryDelayMsFor(loadErrorInfo: LoadErrorHandlingPolicy.LoadErrorInfo): Long {
        var e: Throwable? = loadErrorInfo.exception
        while (e != null) {
            if (e is PlayException && e.permanent) return C.TIME_UNSET
            e = e.cause
        }
        return super.getRetryDelayMsFor(loadErrorInfo)
    }
}
