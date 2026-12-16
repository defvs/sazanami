package io.github.defvs.sazanami.platform

import android.util.Log
import io.github.defvs.sazanami.api.NodeController
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlin.time.Duration.Companion.seconds

/**
 * Keeps the node running while something needs it: a [Hold] each. The node starts when the first hold is taken and
 * stops a few seconds after the last one goes (so that a quick return to the app does not restart it).
 *
 * The app on screen holds it ([Hold.VISIBLE]); background sharing's foreground service ([Hold.SHARING]); running
 * downloads ([Hold.DOWNLOADS]) and the job or service that carries them ([Hold.DOWNLOADS_JOB]); the periodic sync
 * job ([Hold.SYNC]). Playback takes [Hold.PLAYBACK] while it plays
 * (player: `AppServices.platform.keeper.hold(Hold.PLAYBACK)`).
 */
class NodeKeeper(
    private val start: () -> Unit,
    private val stop: suspend () -> Unit,
    private val scope: CoroutineScope,
) {
    constructor(node: NodeController, scope: CoroutineScope) : this(node::start, { node.stop() }, scope)

    private val holds = MutableStateFlow<Set<String>>(emptySet())

    /** The holds taken now. */
    val held: StateFlow<Set<String>> = holds.asStateFlow()

    fun hold(reason: String) = holds.update { it + reason }

    fun release(reason: String) = holds.update { it - reason }

    /** Whether [reason] is held. */
    fun holds(reason: String): Boolean = reason in holds.value

    fun install() {
        scope.launch {
            holds.collectLatest { h ->
                if (h.isNotEmpty()) {
                    start()
                } else {
                    delay(GRACE)
                    Log.i(TAG, "nothing needs the node: stopping it")
                    stop()
                }
            }
        }
    }

    /** Drops every hold and stops the node now (Quit). */
    suspend fun stopAll() {
        holds.value = emptySet()
        stop()
    }

    companion object {
        private const val TAG = "szn-keeper"

        /** How long the node runs on after the last hold goes. */
        val GRACE = 5.seconds
    }
}

/** The reasons to keep the node running ([NodeKeeper.hold]). */
object Hold {
    const val VISIBLE = "visible"
    const val SHARING = "sharing"
    const val DOWNLOADS = "downloads"
    const val DOWNLOADS_JOB = "downloads-job"
    const val SYNC = "sync"
    const val PLAYBACK = "playback"
}
