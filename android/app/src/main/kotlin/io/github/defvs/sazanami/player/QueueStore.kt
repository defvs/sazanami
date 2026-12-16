package io.github.defvs.sazanami.player

import android.content.Context
import android.util.AtomicFile
import android.util.Log
import androidx.core.content.edit
import androidx.media3.common.Player
import io.github.defvs.sazanami.api.ApiJson
import kotlinx.serialization.builtins.ListSerializer
import java.io.File
import java.util.concurrent.Executors

/**
 * The last queue, kept for the system's playback resumption (Bluetooth play while the app is not running, the
 * media resume card), and the shuffle and repeat modes across starts: the tracks in a file of the app's no-backup
 * folder (written off the main thread, only when they changed), the place and modes in preferences.
 */
class QueueStore(context: Context) {
    private val file = AtomicFile(File(File(context.noBackupFilesDir, "player"), "queue.json"))
    private val prefs = context.getSharedPreferences("player", Context.MODE_PRIVATE)
    private val writer = Executors.newSingleThreadExecutor { r -> Thread(r, "szn-queue").apply { isDaemon = true } }

    /** The tracks last written (on the writer's thread). */
    private var written: List<PlayerTrack>? = null

    /** A saved queue: [index] in [tracks], [positionMs] in it. */
    data class Saved(val tracks: List<PlayerTrack>, val index: Int, val positionMs: Long)

    /** Saves [player]'s queue, place and modes; call on the player's thread. */
    fun save(player: Player) {
        val tracks = (0 until player.mediaItemCount).mapNotNull { MediaItems.track(player.getMediaItemAt(it)) }
        prefs.edit {
            putInt(INDEX, player.currentMediaItemIndex.coerceAtLeast(0))
            putLong(POSITION, player.currentPosition.coerceAtLeast(0))
            putBoolean(SHUFFLE, player.shuffleModeEnabled)
            putInt(REPEAT, player.repeatMode)
        }
        writer.execute { write(tracks) }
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
            Saved(it, prefs.getInt(INDEX, 0).coerceIn(0, it.lastIndex), prefs.getLong(POSITION, 0).coerceAtLeast(0))
        }
    } catch (e: Exception) {
        Log.w(TAG, "load: ${e.message}")
        null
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
        val LIST = ListSerializer(PlayerTrack.serializer())
    }
}
