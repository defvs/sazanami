package io.github.defvs.sazanami.player

import android.content.Intent
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.flow.MutableStateFlow

/**
 * What the playback service tells the app's controller beside the media session (same process): whether the
 * service runs, the current track's arrival (for the seek bar), and the text of the last playback error (the
 * session passes errors on as a code and a bare message).
 */
internal object PlayerHub {
    /** The service exists (the controller connects to it while the app is on screen). */
    val alive = MutableStateFlow(false)

    /** The current track's arrival, or null when nothing plays. */
    val arrival = MutableStateFlow<Arrival?>(null)

    /** The last playback error, as the user reads it; null once the player plays again. */
    val error = MutableStateFlow<String?>(null)
}

/** [pcmId]'s arrival: null until the node answered. */
internal data class Arrival(val pcmId: String, val state: TrackArrival?)

/** The intents of the player's notification. */
object PlayerIntents {
    /** Opens the player (the media notification's tap, the lock screen's). */
    const val ACTION_OPEN_PLAYER = "io.github.defvs.sazanami.action.OPEN_PLAYER"

    /** Carries out a player intent, if [intent] is one. */
    fun handle(services: AppServices, intent: Intent?) {
        if (intent?.action == ACTION_OPEN_PLAYER) services.navRequests.open(Route.Player)
    }
}
