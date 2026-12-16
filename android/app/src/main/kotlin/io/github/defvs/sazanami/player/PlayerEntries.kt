package io.github.defvs.sazanami.player

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The player's screens (player). */
fun EntryProviderScope<NavKey>.playerEntries(nav: Navigator) {
    entry<Route.Player> { PlaceholderScreen("Player", nav) }
}
