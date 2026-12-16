package io.github.defvs.sazanami.player

import androidx.media3.common.Player
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * When playback needs the node (`Hold.PLAYBACK` on the platform's keeper, through [hold] and [release]): while it
 * plays, waits for data, or is held back for a while (a call took the audio focus), and for [pausedHoldMs] after a
 * pause, so that play after a short pause goes on at once with the node's peers still connected. Ended, stopped or
 * failed, not at all. Call on the player's thread.
 */
internal class PlaybackHold(
    private val hold: () -> Unit,
    private val release: () -> Unit,
    private val scope: CoroutineScope,
    private val pausedHoldMs: Long = PAUSED_HOLD_MS,
) {
    /** Whether the node is held. */
    var holding = false
        private set

    private var later: Job? = null

    /** Follows the player: its `playWhenReady` and `Player.STATE_*`. */
    fun update(playWhenReady: Boolean, state: Int) {
        val ready = state == Player.STATE_READY || state == Player.STATE_BUFFERING
        when {
            ready && playWhenReady -> {
                later?.cancel()
                later = null
                if (!holding) {
                    holding = true
                    hold()
                }
            }
            ready && holding -> if (later == null) {
                later = scope.launch {
                    delay(pausedHoldMs)
                    later = null
                    letGo()
                }
            }
            else -> letGo()
        }
    }

    /** Lets go now (the service ends, Quit). */
    fun letGo() {
        later?.cancel()
        later = null
        if (holding) {
            holding = false
            release()
        }
    }

    companion object {
        /** How long a paused player keeps the node. */
        const val PAUSED_HOLD_MS = 60_000L
    }
}
