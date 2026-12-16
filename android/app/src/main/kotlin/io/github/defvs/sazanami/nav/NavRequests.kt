package io.github.defvs.sazanami.nav

import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow

/**
 * Navigation asked for from outside the shell (a deep link, a notification's intent, a service): the shell carries
 * out each request once, even when it starts after the ask. One instance for the app: `AppServices.navRequests`.
 */
class NavRequests {
    /** A request for the shell. */
    sealed interface Request {
        /** Open [route] with [Navigator.reveal]. */
        data class Open(val route: Route) : Request

        /** Leave the setup flow for the tabs ([Navigator.finishSetup]). */
        data object FinishSetup : Request
    }

    private val channel = Channel<Request>(capacity = 8, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** The requests, each delivered once. */
    val requests: Flow<Request> = channel.receiveAsFlow()

    /** Asks the shell to open [route]. */
    fun open(route: Route) {
        channel.trySend(Request.Open(route))
    }

    /** Asks the shell to leave the setup flow. */
    fun finishSetup() {
        channel.trySend(Request.FinishSetup)
    }
}

/** Carries out [request] on this navigator. */
fun Navigator.handle(request: NavRequests.Request) = when (request) {
    is NavRequests.Request.Open -> reveal(request.route)
    NavRequests.Request.FinishSetup -> finishSetup()
}
