package io.github.defvs.sazanami.player

import android.content.Context
import android.util.AtomicFile
import android.util.Log
import androidx.annotation.OptIn
import androidx.core.content.edit
import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import io.github.defvs.sazanami.api.ApiJson
import kotlinx.serialization.builtins.ListSerializer
import java.io.File
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * The last queue, kept for the system's playback resumption (Bluetooth play while the app is not running, the
 * media resume card), and the shuffle and repeat modes across starts: the tracks in a file of the app's no-backup
 * folder (written off the main thread, only when they changed), the place, the shuffled play order and the modes in
 * preferences. Saved at each change of the queue, the place or the modes, playing or paused.
 */
class QueueStore(
    context: Context,
    /** Where the tracks file is written (a thread of its own; a test's runs it at once). */
    private val writer: Executor = Executors.newSingleThreadExecutor { r -> Thread(r, "szn-queue").apply { isDaemon = true } },
) {
    private val file = AtomicFile(File(File(context.noBackupFilesDir, "player"), "queue.json"))
    private val prefs = context.getSharedPreferences("player", Context.MODE_PRIVATE)

    /** The tracks last written (on the writer's thread). */
    private var written: List<PlayerTrack>? = null

    /** A saved queue: [index] in [tracks], [positionMs] in it; [order]: its play order in shuffle (list indices). */
    data class Saved(val tracks: List<PlayerTrack>, val index: Int, val positionMs: Long, val order: List<Int>? = null)

    /** Saves [player]'s queue, place and modes; call on the player's thread. */
    fun save(player: Player) {
        val tracks = (0 until player.mediaItemCount).mapNotNull { MediaItems.track(player.getMediaItemAt(it)) }
        val order = if (tracks.size == player.mediaItemCount) shuffleOrder(player) else emptyList()
        prefs.edit {
            putInt(INDEX, player.currentMediaItemIndex.coerceAtLeast(0))
            putLong(POSITION, player.currentPosition.coerceAtLeast(0))
            putBoolean(SHUFFLE, player.shuffleModeEnabled)
            putInt(REPEAT, player.repeatMode)
            putString(ORDER, order.joinToString(","))
        }
        writer.execute { write(tracks) }
    }

    /** [player]'s play order in shuffle (whether shuffle is on or not), as list indices. */
    private fun shuffleOrder(player: Player): List<Int> {
        val tl = player.currentTimeline
        val out = ArrayList<Int>(tl.windowCount)
        var i = tl.getFirstWindowIndex(true)
        while (i != C.INDEX_UNSET && out.size < tl.windowCount) {
            out += i
            i = tl.getNextWindowIndex(i, Player.REPEAT_MODE_OFF, true)
        }
        return out
    }

    /**
     * Saves [player]'s queue after [events] that change it, paused too (tracks added, removed or moved, a seek, the
     * modes); call from the player's listener. An emptied queue leaves the last one saved.
     */
    fun onEvents(player: Player, events: Player.Events) {
        if (player.mediaItemCount > 0 && events.containsAny(*SAVED_ON)) save(player)
    }

    private fun write(tracks: List<PlayerTrack>) {
        if (tracks == written) return
        try {
            file.baseFile.parentFile?.mkdirs()
            val out = file.startWrite()
            try {
                out.write(ApiJson.encodeToString(LIST, tracks).toByteArray())
                file.finishWrite(out)
                written = tracks
            } catch (e: Exception) {
                file.failWrite(out)
                throw e
            }
        } catch (e: Exception) {
            Log.w(TAG, "save: ${e.message}")
        }
    }

    /** The last queue saved, or null (none, or unreadable). Blocking: one file. */
    fun load(): Saved? = try {
        val tracks = if (file.baseFile.exists()) ApiJson.decodeFromString(LIST, file.readFully().decodeToString()) else null
        tracks?.takeIf { it.isNotEmpty() }?.let {
            val order = prefs.getString(ORDER, null).orEmpty().split(',').mapNotNull(String::toIntOrNull)
            Saved(
                it,
                prefs.getInt(INDEX, 0).coerceIn(0, it.lastIndex),
                prefs.getLong(POSITION, 0).coerceAtLeast(0),
                // An order that does not fit the tracks (another queue's: the tracks file is written after) is dropped.
                order.takeIf { o -> o.sorted() == it.indices.toList() },
            )
        }
    } catch (e: Exception) {
        Log.w(TAG, "load: ${e.message}")
        null
    }

    /**
     * The last queue saved, for the system's playback resumption; [player] (null when the queue is only shown, on
     * the resume card) is the one about to play it.
     */
    @OptIn(UnstableApi::class)
    fun resumption(player: ExoPlayer?): Saved? = load()?.also { saved ->
        // The queue set next takes its saved play order in shuffle (not the current track first, the others anew).
        if (player != null && player.mediaItemCount == 0 && saved.order != null) {
            player.setShuffleOrder(QueueShuffleOrder.resuming(saved.order, saved.index))
        }
    }

    /** The shuffle mode saved last. */
    val shuffle: Boolean get() = prefs.getBoolean(SHUFFLE, false)

    /** The repeat mode saved last (`Player.REPEAT_MODE_*`). */
    val repeat: Int get() = prefs.getInt(REPEAT, Player.REPEAT_MODE_OFF)

    private companion object {
        const val TAG = "szn-player"
        const val INDEX = "index"
        const val POSITION = "position"
        const val SHUFFLE = "shuffle"
        const val REPEAT = "repeat"
        const val ORDER = "order"
        val LIST = ListSerializer(PlayerTrack.serializer())
        val SAVED_ON = intArrayOf(
            Player.EVENT_TIMELINE_CHANGED,
            Player.EVENT_MEDIA_ITEM_TRANSITION,
            Player.EVENT_POSITION_DISCONTINUITY,
            Player.EVENT_IS_PLAYING_CHANGED,
            Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED,
            Player.EVENT_REPEAT_MODE_CHANGED,
        )
    }
}
