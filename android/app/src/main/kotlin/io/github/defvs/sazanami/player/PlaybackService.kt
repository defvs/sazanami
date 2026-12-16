package io.github.defvs.sazanami.player

import android.app.PendingIntent
import android.content.Intent
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.extractor.wav.WavExtractor
import androidx.media3.session.CacheBitmapLoader
import androidx.media3.session.DefaultMediaNotificationProvider
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.core.MainActivity
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.platform.Hold
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext

/**
 * The playback service: ExoPlayer reading tracks from the node ([PlayDataSource]) in a Media3 media session, which
 * gives the media notification, the lock screen, Bluetooth and headset buttons, Wear and the system's output
 * switcher. Media3 keeps it in the foreground while it plays, so the queue keeps playing after the app's screens
 * go away; the app's screens are a `MediaController` of it ([SessionPlayerController]).
 *
 * Audio focus and "becoming noisy" (headphones unplugged) are ExoPlayer's. High-resolution PCM (24-bit) is played
 * as float rather than cut to 16 bits. A [MediaLibraryService] so that the system can resume playback (Bluetooth
 * play after a restart, the System UI's resume card) from the last queue ([QueueStore]); its library is empty.
 *
 * Tracks come through the node, so playback holds it ([Hold.PLAYBACK]) while it plays or waits for data to play,
 * and for a minute after a pause ([PlaybackHold]); the node stops 5 s after that unless something else needs it.
 * Quit stops playback with the node.
 */
@OptIn(UnstableApi::class)
class PlaybackService : MediaLibraryService() {
    private lateinit var player: ExoPlayer
    private var session: MediaLibrarySession? = null
    private val scope: CoroutineScope = MainScope()
    private lateinit var previews: Previews
    private lateinit var store: QueueStore
    private var follow: Job? = null

    /** Playback's hold on the node ([Hold.PLAYBACK]). */
    private val hold = PlaybackHold(
        hold = { AppServices.of(this).platform.keeper.hold(Hold.PLAYBACK) },
        release = { AppServices.of(this).platform.keeper.release(Hold.PLAYBACK) },
        scope = scope,
    )

    private val api: SznApi get() = AppServices.of(this).api

    override fun onCreate() {
        super.onCreate()
        store = QueueStore(this)

        val http = PlayHttp { path, limit -> runBlocking { api.raw("GET", path, null, limit) } }
        previews = Previews { path, body -> runBlocking { api.raw("POST", path, body) } }
        val sources = ProgressiveMediaSource.Factory(
            PlayDataSource.Factory(http, previews),
            ExtractorsFactory { arrayOf(WavExtractor()) },
        ).setLoadErrorHandlingPolicy(PlayLoadErrors())

        player = ExoPlayer.Builder(this, DefaultRenderersFactory(this).setEnableAudioFloatOutput(true))
            .setMediaSourceFactory(sources)
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                /* handleAudioFocus= */ true,
            )
            .setHandleAudioBecomingNoisy(true)
            // Tracks may come from peers over Wi-Fi while the screen is off.
            .setWakeMode(C.WAKE_MODE_NETWORK)
            .build()
        player.setShuffleOrder(QueueShuffleOrder(IntArray(0)))
        player.shuffleModeEnabled = store.shuffle
        player.repeatMode = store.repeat
        player.addListener(Follower())

        val open = Intent(this, MainActivity::class.java)
            .setAction(PlayerIntents.ACTION_OPEN_PLAYER)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        session = MediaLibrarySession.Builder(this, player, LibraryCallback())
            .setSessionActivity(
                PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT),
            )
            .setBitmapLoader(CacheBitmapLoader(ArtworkLoader({ api }, scope)))
            .build()

        setMediaNotificationProvider(
            DefaultMediaNotificationProvider.Builder(this)
                .setChannelId(CHANNEL_ID)
                .setChannelName(R.string.player_channel)
                .setNotificationId(NOTIFICATION_ID)
                .build()
                .apply { setSmallIcon(R.drawable.player_notification_icon) },
        )
        PlayerHub.alive.value = true
        followQuit()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    override fun onDestroy() {
        PlayerHub.alive.value = false
        PlayerHub.arrival.value = null
        hold.letGo()
        if (player.mediaItemCount > 0) store.save(player)
        session?.release()
        session = null
        player.release()
        scope.cancel()
        super.onDestroy()
    }

    /** The queue as the player plays it: previews follow it, the arrival of the current track is watched. */
    private inner class Follower : Player.Listener {
        override fun onPlayerError(error: PlaybackException) {
            PlayerHub.error.value = errorText(error)
        }

        override fun onShuffleModeEnabledChanged(shuffleModeEnabled: Boolean) {
            // Shuffle on: the current track first, the others in a new random order.
            if (shuffleModeEnabled && player.mediaItemCount > 0) {
                player.setShuffleOrder(
                    QueueShuffleOrder(QueueShuffleOrder.shuffle(player.mediaItemCount, player.currentMediaItemIndex)),
                )
            }
        }

        override fun onEvents(p: Player, events: Player.Events) {
            if (p.playerError == null) PlayerHub.error.value = null
            hold.update(p.playWhenReady, p.playbackState)
            if (events.containsAny(
                    Player.EVENT_TIMELINE_CHANGED,
                    Player.EVENT_MEDIA_ITEM_TRANSITION,
                    Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED,
                )
            ) {
                previews.setOrder(playOrder())
                val current = p.currentMediaItem?.let(MediaItems::track)
                if (current == null) {
                    if (follow != null) scope.launch(Dispatchers.IO) { previews.stopAll() }
                    follow?.cancel()
                    follow = null
                    PlayerHub.arrival.value = null
                } else if (current.pcmId != PlayerHub.arrival.value?.pcmId || follow == null) {
                    watch(current)
                }
            }
            if (events.containsAny(Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_IS_PLAYING_CHANGED) &&
                p.mediaItemCount > 0
            ) {
                store.save(p)
            }
        }
    }

    /**
     * Quit (the node's notification, the Library menu) drops every hold and stops the node: playback stops too and
     * the service ends (the queue and its place kept for the system's resume), which removes its notification.
     */
    private fun followQuit() {
        val platform = AppServices.of(this).platform
        scope.launch {
            // Only Quit itself: a headset's play after Quit plays (and holds the node again).
            var quit = platform.quitting
            platform.keeper.held.collect {
                val now = platform.quitting
                if (now && !quit) {
                    hold.letGo()
                    pauseAllPlayersAndStopSelf()
                }
                quit = now
            }
        }
    }

    /** What the user reads for [e]: the node's words when it refused the track, else what went wrong. */
    private fun errorText(e: PlaybackException): String {
        var c: Throwable? = e
        while (c != null) {
            if (c is PlayException) return c.message ?: getString(R.string.player_error)
            c = c.cause
        }
        // PlaybackException's codes: 3xxx parsing, 4xxx decoding, 5xxx audio output.
        return when (e.errorCode / 1000) {
            3, 4 -> getString(R.string.player_error_format)
            5 -> getString(R.string.player_error_output)
            else -> getString(R.string.player_error)
        }
    }

    /** The queue in the order it plays, from its first track. */
    private fun playOrder(): List<PlayerTrack> {
        val tl = player.currentTimeline
        if (tl.isEmpty) return emptyList()
        val out = ArrayList<PlayerTrack>(tl.windowCount)
        val shuffle = player.shuffleModeEnabled
        var i = tl.getFirstWindowIndex(shuffle)
        while (i != C.INDEX_UNSET && out.size < tl.windowCount) {
            MediaItems.track(player.getMediaItemAt(i))?.let(out::add)
            i = tl.getNextWindowIndex(i, Player.REPEAT_MODE_OFF, shuffle)
        }
        return out
    }

    /**
     * The current track: its preview asked for (when not held), then its arrival read from the node, often while it
     * arrives (the seek bar shows it), then each [KEEPALIVE_MS] (a preview not read for 2 minutes is removed, and
     * ExoPlayer stops reading while its buffer is full or while paused).
     */
    private fun watch(track: PlayerTrack) {
        follow?.cancel()
        PlayerHub.arrival.value = Arrival(track.pcmId, if (track.held) TrackArrival(held = true, state = "held") else null)
        follow = scope.launch {
            if (!track.held) withContext(Dispatchers.IO) { previews.ensure(track.pcmId) }
            val node = AppServices.of(this@PlaybackService).node
            while (isActive) {
                // Paused, the node may stop: wait for it rather than ask a stopped node each second.
                node.state.first { it is NodeState.Running }
                val a = withContext(Dispatchers.IO) { arrivalOf(track.pcmId) }
                if (a != null) PlayerHub.arrival.value = Arrival(track.pcmId, a)
                if (a != null && (a.held || a.state == "held")) break
                delay(if (a == null || !a.complete) ARRIVING_POLL_MS else KEEPALIVE_MS)
            }
        }
    }

    private suspend fun arrivalOf(pcmId: String): TrackArrival? =
        when (val r = api.raw("GET", "/api/play/$pcmId/state", null, 1 shl 16)) {
            is ApiResult.Ok -> r.value.takeIf { it.isSuccess }?.let { TrackArrival.parse(it.body) }
            is ApiResult.Failure -> null
        }

    private inner class LibraryCallback : MediaLibrarySession.Callback {
        /** Items from controllers arrive without their URI: rebuilt from the track they carry. */
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> {
            val out = mediaItems.mapNotNull(MediaItems::resolved)
            return if (out.size == mediaItems.size) {
                Futures.immediateFuture(out.toMutableList())
            } else {
                Futures.immediateFailedFuture(UnsupportedOperationException("not a track"))
            }
        }

        /** The last queue, for the system's resume card and Bluetooth play. */
        override fun onPlaybackResumption(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            isForPlayback: Boolean,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val saved = store.load()
                ?: return Futures.immediateFailedFuture(UnsupportedOperationException("nothing played yet"))
            return Futures.immediateFuture(
                MediaSession.MediaItemsWithStartPosition(saved.tracks.map(MediaItems::of), saved.index, saved.positionMs),
            )
        }

        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> = Futures.immediateFuture(
            LibraryResult.ofItem(
                MediaItem.Builder()
                    .setMediaId(ROOT_ID)
                    .setMediaMetadata(MediaMetadata.Builder().setIsBrowsable(true).setIsPlayable(false).build())
                    .build(),
                params,
            ),
        )

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> =
            Futures.immediateFuture(LibraryResult.ofItemList(ImmutableList.of(), params))
    }

    companion object {
        /** The media notification's channel and ID (other areas' notifications use other ones). */
        const val CHANNEL_ID = "playback"
        const val NOTIFICATION_ID = 7301
        private const val ROOT_ID = "root"
        private const val ARRIVING_POLL_MS = 1_000L
        private const val KEEPALIVE_MS = 30_000L
    }
}
