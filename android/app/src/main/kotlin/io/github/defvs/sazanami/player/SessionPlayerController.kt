package io.github.defvs.sazanami.player

import android.content.ComponentName
import android.content.Context
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable

/**
 * The app's [PlayerController]: a Media3 `MediaController` of the [PlaybackService], connected while the app is on
 * screen and the service runs (or a command needs it, which starts the service). The service plays on its own
 * otherwise; the controller catches up when it connects again.
 */
class SessionPlayerController(context: Context, private val api: () -> SznApi) : PlayerController {
    private val app = context.applicationContext
    private val scope = MainScope()
    private var controller: MediaController? = null
    private var connecting: ListenableFuture<MediaController>? = null
    private val pending = mutableListOf<(MediaController) -> Unit>()
    private var onScreen = false

    private val mutableState = MutableStateFlow(PlayerState())
    override val state: StateFlow<PlayerState> = mutableState.asStateFlow()

    private val mutableProgress = MutableStateFlow(PlayerProgress())
    override val progress: StateFlow<PlayerProgress> = mutableProgress.asStateFlow()

    private val mutableMessages = MutableSharedFlow<String>(extraBufferCapacity = 8)
    override val messages: SharedFlow<String> = mutableMessages.asSharedFlow()

    /** The queue as last read from the controller (read again when its timeline changes). */
    private var queue: List<PlayerTrack> = emptyList()
    private var ticker: Job? = null

    init {
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                onScreen = true
                if (PlayerHub.alive.value) connect()
            }

            // Off screen the service plays on its own (and may stop when it is done).
            override fun onStop(owner: LifecycleOwner) {
                onScreen = false
                if (pending.isEmpty()) disconnect()
            }
        })
        scope.launch {
            PlayerHub.alive.collect { alive ->
                if (alive && onScreen) {
                    connect()
                } else if (!alive) {
                    disconnect()
                    queue = emptyList()
                    mutableState.value = PlayerState()
                    mutableProgress.value = PlayerProgress()
                }
            }
        }
        scope.launch { PlayerHub.arrival.collect { updateProgress() } }
        scope.launch { PlayerHub.error.collect { updateState() } }
    }

    // ---- Connection ------------------------------------------------------------------------------------------

    private fun connect() {
        if (controller != null || connecting != null) return
        val token = SessionToken(app, ComponentName(app, PlaybackService::class.java))
        val future = MediaController.Builder(app, token)
            .setApplicationLooper(Looper.getMainLooper())
            .setListener(object : MediaController.Listener {
                override fun onDisconnected(controller: MediaController) {
                    if (this@SessionPlayerController.controller === controller) {
                        this@SessionPlayerController.controller = null
                        stopTicker()
                    }
                }
            })
            .buildAsync()
        connecting = future
        future.addListener({
            if (connecting !== future) return@addListener
            connecting = null
            val c = try {
                future.get()
            } catch (e: Exception) {
                Log.w(TAG, "connect: ${e.message}")
                pending.clear()
                return@addListener
            }
            controller = c
            c.addListener(listener)
            queue = readQueue(c)
            updateState()
            updateProgress()
            if (c.isPlaying || c.playbackState == Player.STATE_BUFFERING) startTicker()
            val run = pending.toList()
            pending.clear()
            run.forEach { it(c) }
            // Commands sent while the app is away (a notification, a test hook): let the session take them in before
            // letting go of it, so that the service, playing by then, keeps itself alive.
            if (!onScreen) {
                scope.launch {
                    delay(LINGER_MS)
                    if (!onScreen && pending.isEmpty() && controller === c) disconnect()
                }
            }
        }, ContextCompat.getMainExecutor(app))
    }

    private fun disconnect() {
        connecting?.let { MediaController.releaseFuture(it) }
        connecting = null
        controller?.let {
            it.removeListener(listener)
            it.release()
        }
        controller = null
        stopTicker()
    }

    /** Runs [f] with the controller, connecting first when needed (which starts the service). */
    private fun withController(f: (MediaController) -> Unit) {
        val c = controller
        if (c != null && c.isConnected) {
            f(c)
        } else {
            pending += f
            connect()
        }
    }

    private val listener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) {
            val c = controller ?: return
            if (events.contains(Player.EVENT_TIMELINE_CHANGED)) queue = readQueue(c)
            updateState()
            updateProgress()
            if (c.isPlaying || c.playbackState == Player.STATE_BUFFERING) startTicker() else stopTicker()
        }
    }

    // ---- State -----------------------------------------------------------------------------------------------

    private fun readQueue(c: MediaController): List<PlayerTrack> =
        (0 until c.mediaItemCount).map { i ->
            val item = c.getMediaItemAt(i)
            MediaItems.track(item) ?: PlayerTrack(item.mediaId)
        }

    private fun playOrder(c: MediaController): List<Int> {
        val tl = c.currentTimeline
        if (tl.isEmpty) return emptyList()
        if (!c.shuffleModeEnabled) return List(tl.windowCount) { it }
        val out = ArrayList<Int>(tl.windowCount)
        var i = tl.getFirstWindowIndex(true)
        while (i != C.INDEX_UNSET && out.size < tl.windowCount) {
            out += i
            i = tl.getNextWindowIndex(i, Player.REPEAT_MODE_OFF, true)
        }
        return out
    }

    private fun updateState() {
        val c = controller ?: return
        val s = c.playbackState
        mutableState.value = PlayerState(
            queue = queue,
            index = if (queue.isEmpty()) -1 else c.currentMediaItemIndex.coerceIn(0, queue.lastIndex),
            playing = c.playWhenReady && (s == Player.STATE_READY || s == Player.STATE_BUFFERING),
            buffering = s == Player.STATE_BUFFERING,
            ended = s == Player.STATE_ENDED,
            error = c.playerError?.let { PlayerHub.error.value ?: app.getString(R.string.player_error) },
            shuffle = c.shuffleModeEnabled,
            repeat = when (c.repeatMode) {
                Player.REPEAT_MODE_ALL -> RepeatMode.All
                Player.REPEAT_MODE_ONE -> RepeatMode.One
                else -> RepeatMode.Off
            },
            hasNext = c.hasNextMediaItem(),
            hasPrevious = c.hasPreviousMediaItem(),
            order = playOrder(c),
        )
        mutableState.value.current?.let(::findCover)
    }

    // ---- Covers ----------------------------------------------------------------------------------------------

    /** The full-size cover found for each release asked about (null: none, or still asked). */
    private val covers = mutableMapOf<String, String?>()

    /**
     * The release's full-size cover for [track] when it has only the thumbnail (256 px, blurred on a phone's
     * player): the release's cover file, fetched from peers when the node does not hold it (as the desktop does for
     * a log), then set on the queue's tracks of that release (their artwork in the notification too).
     */
    private fun findCover(track: PlayerTrack) {
        val release = track.release ?: return
        if (track.cover != null || release.id.startsWith("local-")) return
        if (covers.containsKey(release.id)) {
            covers[release.id]?.let { setCover(release.id, it) }
            return
        }
        covers[release.id] = null
        scope.launch {
            val blob = fetchCover(release.id)
            covers[release.id] = blob
            if (blob != null) setCover(release.id, blob)
        }
    }

    private suspend fun fetchCover(releaseId: String): String? {
        val answer = (api().get<ReleaseAnswer>("/api/release/$releaseId") as? ApiResult.Ok)?.value ?: return null
        val row = answer.files.firstOrNull { it.role == "cover" && it.blob != null } ?: return null
        if (row.held) return row.blob
        val record = answer.record ?: return null
        val path = row.path ?: return null
        return when (val r = api().post<FetchAnswer, FetchBody>("/api/files/fetch", FetchBody(record, listOf(path)))) {
            is ApiResult.Ok -> r.value.files.firstOrNull { it.path == path && it.held }?.let { it.blob ?: row.blob }
            is ApiResult.Failure -> null.also { Log.i(TAG, "cover of $releaseId: ${r.message}") }
        }
    }

    /** Sets [blob] as the cover of the queue's tracks of [releaseId] (the same items: playback goes on). */
    private fun setCover(releaseId: String, blob: String) {
        val c = controller?.takeIf { it.isConnected } ?: return
        for (i in 0 until c.mediaItemCount) {
            val t = MediaItems.track(c.getMediaItemAt(i)) ?: continue
            if (t.release?.id == releaseId && t.cover == null) c.replaceMediaItem(i, MediaItems.of(t.copy(cover = blob)))
        }
    }

    private fun updateProgress() {
        val c = controller ?: return
        val current = mutableState.value.current
        val known = current?.seconds?.let { (it * 1000).toLong() } ?: 0
        val duration = c.duration.takeIf { it != C.TIME_UNSET && it > 0 } ?: known
        val arrival = PlayerHub.arrival.value?.takeIf { it.pcmId == current?.pcmId }?.state
        mutableProgress.value = PlayerProgress(
            positionMs = c.currentPosition.coerceAtLeast(0),
            durationMs = duration,
            bufferedMs = c.bufferedPosition.coerceAtLeast(0),
            arrived = when {
                current == null -> 0f
                current.held -> 1f
                else -> arrival?.fraction ?: 0f
            },
        )
    }

    private fun startTicker() {
        if (ticker?.isActive == true) return
        ticker = scope.launch {
            while (isActive) {
                updateProgress()
                delay(TICK_MS)
            }
        }
    }

    private fun stopTicker() {
        ticker?.cancel()
        ticker = null
    }

    // ---- Commands --------------------------------------------------------------------------------------------

    override fun play(tracks: List<PlayerTrack>, startIndex: Int) {
        if (tracks.isEmpty()) {
            mutableMessages.tryEmit(app.getString(R.string.player_no_tracks))
            return
        }
        val items = tracks.map(MediaItems::of)
        withController { c ->
            c.setMediaItems(items, startIndex.coerceIn(0, items.lastIndex), 0)
            c.prepare()
            c.play()
        }
    }

    override fun playRelease(releaseId: String, startPcmId: String?) {
        scope.launch {
            when (val r = api().get<ReleaseAnswer>("/api/release/$releaseId")) {
                is ApiResult.Ok -> {
                    val tracks = r.value.tracks()
                    play(tracks, tracks.indexOfFirst { it.pcmId == startPcmId }.coerceAtLeast(0))
                }
                is ApiResult.Failure -> mutableMessages.tryEmit(r.message)
            }
        }
    }

    override fun playNext(tracks: List<PlayerTrack>) = insert(tracks, next = true)

    override fun addToQueue(tracks: List<PlayerTrack>) = insert(tracks, next = false)

    private fun insert(tracks: List<PlayerTrack>, next: Boolean) {
        if (tracks.isEmpty()) return
        val items = tracks.map(MediaItems::of)
        withController { c ->
            if (c.mediaItemCount == 0) {
                c.setMediaItems(items)
                c.prepare()
                c.play()
                return@withController
            }
            // In shuffle the queue's play order puts inserted tracks after the one before them (QueueShuffleOrder):
            // the end of the play order is after its last track.
            val at = when {
                next -> c.currentMediaItemIndex + 1
                c.shuffleModeEnabled -> c.currentTimeline.getLastWindowIndex(true) + 1
                else -> c.mediaItemCount
            }
            c.addMediaItems(at, items)
            if (c.playbackState == Player.STATE_ENDED) {
                c.seekToNextMediaItem()
                c.play()
            }
        }
    }

    override fun toggle() = withController { c ->
        if (c.playerError != null) {
            c.prepare()
            c.play()
        } else if (c.playWhenReady && c.playbackState != Player.STATE_ENDED) {
            c.pause()
        } else {
            if (c.playbackState == Player.STATE_ENDED) c.seekToDefaultPosition(c.currentMediaItemIndex)
            if (c.playbackState == Player.STATE_IDLE) c.prepare()
            c.play()
        }
    }

    override fun pause() = withController { it.pause() }

    override fun resume() = withController { c ->
        if (c.playbackState == Player.STATE_IDLE) c.prepare()
        c.play()
    }

    override fun next() = withController { c ->
        if (!c.hasNextMediaItem()) return@withController
        c.seekToNextMediaItem()
        afterSkip(c)
    }

    override fun previous() = withController { c ->
        if (c.currentPosition > RESTART_MS || !c.hasPreviousMediaItem()) {
            c.seekTo(0)
        } else {
            c.seekToPreviousMediaItem()
        }
        afterSkip(c)
    }

    override fun seekTo(positionMs: Long) = withController { c ->
        c.seekTo(positionMs.coerceAtLeast(0))
        updateProgress()
    }

    override fun skipTo(index: Int) = withController { c ->
        if (index !in 0 until c.mediaItemCount) return@withController
        c.seekToDefaultPosition(index)
        afterSkip(c)
        c.play()
    }

    /** After an error the player is idle: a skip plays the new track. */
    private fun afterSkip(c: MediaController) {
        if (c.playbackState == Player.STATE_IDLE) {
            c.prepare()
            c.play()
        }
    }

    override fun removeAt(index: Int) = withController { c ->
        if (index in 0 until c.mediaItemCount) c.removeMediaItem(index)
    }

    override fun move(from: Int, to: Int) = withController { c ->
        if (from in 0 until c.mediaItemCount && to in 0 until c.mediaItemCount && from != to) c.moveMediaItem(from, to)
    }

    override fun setShuffle(on: Boolean) = withController { it.shuffleModeEnabled = on }

    override fun setRepeat(mode: RepeatMode) = withController { c ->
        c.repeatMode = when (mode) {
            RepeatMode.Off -> Player.REPEAT_MODE_OFF
            RepeatMode.All -> Player.REPEAT_MODE_ALL
            RepeatMode.One -> Player.REPEAT_MODE_ONE
        }
    }

    override fun stop() = withController { c ->
        c.stop()
        c.clearMediaItems()
    }

    /** `GET /api/release/{id}`: what the player needs of it. */
    @Serializable
    private data class ReleaseAnswer(
        val id: String,
        val record: String? = null,
        val title: String = "",
        val artist: String = "",
        val year: Int? = null,
        val thumb: String? = null,
        val discs: List<Disc> = emptyList(),
        val files: List<FileRow> = emptyList(),
    ) {
        @Serializable
        data class Disc(val tracks: List<PlayerTrack> = emptyList())

        @Serializable
        data class FileRow(
            val path: String? = null,
            val role: String = "",
            val blob: String? = null,
            val held: Boolean = false,
        )

        /** Its tracks in order, with the release (and its record) and its cover when held. */
        fun tracks(): List<PlayerTrack> {
            val release = PlayerRelease(id, title, artist, year, record)
            val cover = files.firstOrNull { it.role == "cover" && it.held && it.blob != null }?.blob
            return discs.flatMap { it.tracks }.map { t ->
                t.copy(
                    release = release,
                    thumb = t.thumb ?: thumb,
                    cover = t.cover ?: cover,
                    artist = t.artist.ifEmpty { artist },
                )
            }
        }
    }

    /** `POST /api/files/fetch`. */
    @Serializable
    private data class FetchBody(val record: String, val paths: List<String>)

    @Serializable
    private data class FetchAnswer(val files: List<ReleaseAnswer.FileRow> = emptyList())

    private companion object {
        const val TAG = "szn-player"
        const val TICK_MS = 250L

        /** Previous goes back to the track's start past this point (as on the desktop). */
        const val RESTART_MS = 3_000L
        const val LINGER_MS = 10_000L
    }
}
