package io.github.defvs.sazanami.player

import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.RawAnswer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** A blocking `POST` to the node (JSON body) for the player's threads. */
fun interface PlayPost {
    fun post(path: String, body: String): ApiResult<RawAnswer>
}

/**
 * The previews the player asks for (SPEC §10, `POST /api/preview`): before a track not held here plays, the node
 * fetches it and the next tracks of its release in the play order, each from its start, so that they arrive while
 * the first plays (as the desktop player does). A new run for the track that plays replaces the previews asked before
 * (`replace`); a track of the last run that the node dropped (a preview not read for 2 minutes, a node restarted), or
 * another track a loader reads ahead (the next release's first track, preloaded while the current one plays), is
 * asked without replacing, so that the playing track's preview stays.
 *
 * Thread-safe: [setOrder] from the player's thread, [request] from loader threads, [ensure] from any background
 * thread. Requests block.
 */
class Previews(private val post: PlayPost) : PreviewRequester {
    private val lock = Any()

    /** The queue in play order (from the current track's point of view, the ones after it follow). */
    private var order: List<PlayerTrack> = emptyList()

    /** The tracks of the last preview asked for. */
    private var lastRun: List<String> = emptyList()

    /** The track [ensure] asked for last: the one playing. */
    private var playing: String? = null

    fun setOrder(tracks: List<PlayerTrack>) = synchronized(lock) { order = tracks }

    /** Forgets the last run (the queue was stopped); the node's previews end on their own or by [stopAll]. */
    fun forget() = synchronized(lock) {
        lastRun = emptyList()
        playing = null
    }

    /**
     * Before [pcmId] plays: a preview of it and the following tracks of its release, unless they are held or the
     * last run has them. Returns an error to show, or null.
     */
    fun ensure(pcmId: String): String? = ask(pcmId, again = false)

    /** The node does not know [pcmId] (404): ask for it now. */
    override fun request(pcmId: String): String? = ask(pcmId, again = true)

    /** `POST /api/preview/stop`: the player stopped. */
    fun stopAll() {
        forget()
        post.post("/api/preview/stop", "{}")
    }

    private fun ask(pcmId: String, again: Boolean): String? {
        val (run, record, replace) = synchronized(lock) {
            val i = order.indexOfFirst { it.pcmId == pcmId }
            val track = order.getOrNull(i) ?: PlayerTrack(pcmId)
            if (track.held) return null
            if (!again) playing = pcmId
            val inLast = pcmId in lastRun
            if (inLast && !again) return null
            val run = if (i < 0) {
                listOf(pcmId)
            } else {
                runFrom(order, i)
            }
            val replace = !inLast && pcmId == playing
            lastRun = if (replace) run else (lastRun + run).distinct()
            Triple(run, recordOf(track), replace)
        }
        val body = ApiJson.encodeToString(PreviewAsk.serializer(), PreviewAsk(run, record, replace))
        return when (val r = post.post("/api/preview", body)) {
            is ApiResult.Ok -> if (r.value.isSuccess) {
                null
            } else {
                synchronized(lock) { lastRun = lastRun - run.toSet() }
                errorText(r.value)
            }
            // The node is not up yet: the data source asks again when it answers.
            is ApiResult.Failure -> {
                synchronized(lock) { lastRun = lastRun - run.toSet() }
                null
            }
        }
    }

    @Serializable
    private data class PreviewAsk(
        @SerialName("pcm_ids") val pcmIds: List<String>,
        val record: String? = null,
        val replace: Boolean,
    )

    companion object {
        /**
         * The tracks to fetch for [order]'s track at [index]: it and the ones after it in the play order that are
         * not held and belong to its release (a preview is one download of one version).
         */
        fun runFrom(order: List<PlayerTrack>, index: Int): List<String> {
            val first = order[index]
            val release = first.release?.id
            val out = mutableListOf(first.pcmId)
            for (t in order.subList(index + 1, order.size)) {
                if (release == null || t.release?.id != release) break
                if (!t.held && t.pcmId !in out) out += t.pcmId
            }
            return out
        }

        /** The record (or version) the release shows; a local release has none (the node picks one). */
        fun recordOf(t: PlayerTrack): String? {
            val r = t.release ?: return null
            val rec = r.record?.takeIf { it.isNotEmpty() } ?: r.id
            return rec.takeUnless { it.isEmpty() || it.startsWith("local-") }
        }

        private fun errorText(a: RawAnswer): String {
            val text = a.body.decodeToString()
            return Regex(""""error"\s*:\s*"((?:[^"\\]|\\.)*)"""").find(text)?.groupValues?.get(1)
                ?: "The node refused the preview (HTTP ${a.status})."
        }
    }
}

/** `GET /api/play/{pcm_id}/state`: what of a track the node has. */
@Serializable
data class TrackArrival(
    val held: Boolean = false,
    val size: Long? = null,
    val ready: Long = 0,
    val seconds: Double? = null,
    /** `held`, `arriving`, `waiting`, `failed` or `none`. */
    val state: String = "none",
    val error: String? = null,
) {
    /** The part of the file here, 0 to 1. */
    val fraction: Float
        get() = when {
            held || state == "held" -> 1f
            size == null || size <= 0 -> 0f
            else -> (ready.toFloat() / size).coerceIn(0f, 1f)
        }

    /** All of it is here (no need to keep asking). */
    val complete: Boolean get() = held || state == "held" || (size != null && size > 0 && ready >= size)

    companion object {
        fun parse(body: ByteArray): TrackArrival? = try {
            ApiJson.decodeFromString(serializer(), body.decodeToString())
        } catch (_: Exception) {
            null
        }
    }
}
