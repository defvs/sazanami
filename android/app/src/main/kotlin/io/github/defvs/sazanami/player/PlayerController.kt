package io.github.defvs.sazanami.player

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/**
 * The player, for every area: play tracks, add them to the queue, follow what plays. One instance for the app:
 * `LocalAppServices.current.player` in Compose, `AppServices.of(context).player` elsewhere. Calls return at once
 * (the work happens on the player's own thread and in the playback service); call them from the main thread.
 *
 * ```
 * val player = LocalAppServices.current.player
 * player.play(tracks, startIndex = i)              // a track list (a release's, a search's), from track i
 * player.playRelease(release.id, track.pcmId)      // a release from one of its tracks (null: the first)
 * player.playNext(listOf(track)); player.addToQueue(tracks)
 * val state by player.state.collectAsStateWithLifecycle()
 * val playingThis = state.current?.release?.id == release.id && state.playing
 * ```
 *
 * Tracks not held here are fetched first (`POST /api/preview`) and play while they arrive, as on the desktop.
 * Failures (a release without tracks, a track no peer has) show as [PlayerState.error] in the mini player and the
 * player, and as one-time [messages] (the mini player shows them in a snackbar).
 *
 * Stable interface: members are only ever added.
 */
interface PlayerController {
    /** What plays and the queue; changes on every player event, not with the position (see [progress]). */
    val state: StateFlow<PlayerState>

    /** The position in the current track, updated a few times a second while collected. */
    val progress: StateFlow<PlayerProgress>

    /** Short messages for the user ("No tracks."), each delivered once. */
    val messages: Flow<String>

    /** Replaces the queue with [tracks] and plays from [startIndex]. An empty list says "No tracks.". */
    fun play(tracks: List<PlayerTrack>, startIndex: Int = 0)

    /**
     * Fetches the release ([releaseId]: its `id` as the API gives it) and plays all its tracks, from the one with
     * [startPcmId] (null or not found: the first).
     */
    fun playRelease(releaseId: String, startPcmId: String? = null)

    /** Puts [tracks] right after the current one (plays them when nothing plays). */
    fun playNext(tracks: List<PlayerTrack>)

    /** Adds [tracks] at the end of the queue (plays them when nothing plays). */
    fun addToQueue(tracks: List<PlayerTrack>)

    /** Play when paused, pause when playing (or buffering); again from the start after the end, retry after an error. */
    fun toggle()

    fun pause()

    fun resume()

    /** The next track in the queue, if any. */
    fun next()

    /** The start of the track when more than 3 s in (or the first track), else the previous track. */
    fun previous()

    /** Moves to [positionMs] in the current track. */
    fun seekTo(positionMs: Long)

    /** Plays the track at [index] of [PlayerState.queue]. */
    fun skipTo(index: Int)

    /** Removes the track at [index] of [PlayerState.queue]. */
    fun removeAt(index: Int)

    /** Moves the track at [from] of the queue to [to]. */
    fun move(from: Int, to: Int)

    fun setShuffle(on: Boolean)

    fun setRepeat(mode: RepeatMode)

    /** Stops and empties the queue. */
    fun stop()
}

/** Repeat: none (stop after the last track), the whole queue, or the current track. */
enum class RepeatMode { Off, All, One }

/**
 * A track to play, as the API's track rows give it (SPEC §10, Rows): decode a track row straight into this class
 * with `api.get`, or build one. [pcmId] is required; the rest is shown (title, artist, cover) or used to fetch it
 * ([held], [release] with its `record`).
 */
@Serializable
data class PlayerTrack(
    @SerialName("pcm_id") val pcmId: String,
    val title: String = "",
    val artist: String = "",
    val seconds: Double? = null,
    val disc: Int? = null,
    val n: Int? = null,
    /** In a library folder here: played at once, without fetching. */
    val held: Boolean = false,
    /** The release's thumbnail blob (`ApiImage(thumb)`). */
    val thumb: String? = null,
    /** A larger cover blob when known (the release's `cover` file, held). The player prefers it to [thumb]. */
    val cover: String? = null,
    val release: PlayerRelease? = null,
) {
    /** The picture to show, the largest known. */
    val picture: String? get() = cover ?: thumb
}

/** The release a [PlayerTrack] belongs to (a track row's `release`, with the `record` from a release page). */
@Serializable
data class PlayerRelease(
    val id: String,
    val title: String = "",
    val artist: String = "",
    val year: Int? = null,
    /** The record the track is fetched by (default: the release's `id`, unless local). */
    val record: String? = null,
)

/** What the player is doing. */
data class PlayerState(
    /** The queue, in its own order (shuffle changes only the play order). */
    val queue: List<PlayerTrack> = emptyList(),
    /** The current track's index in [queue], -1 when the queue is empty. */
    val index: Int = -1,
    /** Playback is on: playing, or buffering in order to play (the Pause button shows). */
    val playing: Boolean = false,
    /** Waiting for audio: the track's first bytes, or bytes past what has arrived. */
    val buffering: Boolean = false,
    /** The queue played to its end. */
    val ended: Boolean = false,
    /** Why the current track does not play, or null. */
    val error: String? = null,
    val shuffle: Boolean = false,
    val repeat: RepeatMode = RepeatMode.Off,
    val hasNext: Boolean = false,
    val hasPrevious: Boolean = false,
    /** [queue]'s indices in the order they play: in order, or shuffled. */
    val order: List<Int> = emptyList(),
) {
    val current: PlayerTrack? get() = queue.getOrNull(index)

    /** Something is in the queue (the mini player shows). */
    val active: Boolean get() = current != null
}

/** Where playback is in the current track. Times in milliseconds; 0 when unknown. */
data class PlayerProgress(
    val positionMs: Long = 0,
    val durationMs: Long = 0,
    /** What the player has read ahead, up to here. */
    val bufferedMs: Long = 0,
    /** The part of the track the node has here, 0 to 1 (1 for a track held here). */
    val arrived: Float = 0f,
) {
    val fraction: Float get() = if (durationMs > 0) (positionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f
}
