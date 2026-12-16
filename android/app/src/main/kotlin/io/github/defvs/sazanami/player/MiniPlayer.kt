package io.github.defvs.sazanami.player

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import io.github.defvs.sazanami.nav.Navigator

/**
 * The mini player: the shell shows it above the navigation bar (below the content on tablets) on every screen but
 * full-screen ones. Nothing while nothing plays. Tapping it opens [io.github.defvs.sazanami.nav.Route.Player].
 */
@Composable
fun MiniPlayer(nav: Navigator, modifier: Modifier = Modifier) {
    // The player area fills this in; the slot takes no space until then.
}
