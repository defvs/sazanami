package io.github.defvs.sazanami.player

import android.app.Application
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.util.concurrent.Executor

/** The queue kept for the system's playback resumption, saved from a real player as the playback service does. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class QueueStoreTest {
    private val context: Application = ApplicationProvider.getApplicationContext()
    private val now = Executor { it.run() }
    private val players = mutableListOf<ExoPlayer>()

    @After
    fun release() = players.forEach { it.release() }

    private fun track(i: Int) = PlayerTrack("%064x".format(i + 1), title = "Track $i")

    /** A player as the service builds it, its queue saved by [store] as the service's listener does. */
    private fun player(store: QueueStore): ExoPlayer = ExoPlayer.Builder(context).build().also { p ->
        players += p
        p.setShuffleOrder(QueueShuffleOrder(IntArray(0)))
        p.shuffleModeEnabled = store.shuffle
        p.repeatMode = store.repeat
        p.addListener(
            object : Player.Listener {
                override fun onEvents(player: Player, events: Player.Events) = store.onEvents(player, events)
            },
        )
    }

    private fun idle() = shadowOf(Looper.getMainLooper()).idle()

    private fun playOrder(p: Player): List<Int> {
        val tl = p.currentTimeline
        val out = mutableListOf<Int>()
        var i = tl.getFirstWindowIndex(true)
        while (i != C.INDEX_UNSET && out.size < tl.windowCount) {
            out += i
            i = tl.getNextWindowIndex(i, Player.REPEAT_MODE_OFF, true)
        }
        return out
    }

    /**
     * APPS-32. The queue is saved on a track change or a play/pause only: tracks added or removed while paused, a seek
     * within the track and shuffle turned on while paused are lost if the app goes before the next play.
     */
    @Test
    fun editsMadeWhilePausedAreSaved() {
        val store = QueueStore(context, now)
        val p = player(store)
        p.setMediaItems((0 until 3).map { MediaItems.of(track(it)) }, 0, 0)
        idle()
        p.addMediaItem(MediaItems.of(track(3)))
        p.removeMediaItem(1)
        p.seekTo(30_000)
        p.shuffleModeEnabled = true
        idle()
        val saved = QueueStore(context, now).load()!!
        assertEquals(listOf(track(0), track(2), track(3)), saved.tracks)
        assertEquals(0, saved.index)
        assertEquals(30_000L, saved.positionMs)
        assertTrue("shuffle turned on while paused", QueueStore(context, now).shuffle)
    }

    /**
     * APPS-32. In shuffle, the queue the system resumes plays in a new order (its current track first, the tracks
     * already played again after it), not the order it had.
     */
    @Test
    fun theShuffleOrderIsKept() {
        val store = QueueStore(context, now)
        val p = player(store)
        val order = intArrayOf(5, 2, 7, 0, 3, 6, 1, 4)
        p.setMediaItems((0 until 8).map { MediaItems.of(track(it)) }, 0, 0)
        p.setShuffleOrder(QueueShuffleOrder(order))
        p.shuffleModeEnabled = true
        idle()
        assertEquals(order.toList(), playOrder(p))
        // As on a pause.
        store.save(p)

        // The service started again by the system's resume, as PlaybackService.onCreate and onPlaybackResumption do.
        val again = QueueStore(context, now)
        val q = player(again)
        val saved = again.resumption(q)!!
        q.setMediaItems(saved.tracks.map(MediaItems::of), saved.index, saved.positionMs)
        idle()
        assertTrue(q.shuffleModeEnabled)
        assertEquals(0, q.currentMediaItemIndex)
        assertEquals("the resumed queue plays in another order", order.toList(), playOrder(q))
    }
}
