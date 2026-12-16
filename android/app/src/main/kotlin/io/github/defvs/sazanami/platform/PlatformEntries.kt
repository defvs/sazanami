package io.github.defvs.sazanami.platform

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The platform's screens (plat): the setup's Permissions step, Background and battery. */
fun EntryProviderScope<NavKey>.platformEntries(nav: Navigator) {
    entry<Route.SetupPermissions> { PlaceholderScreen("Permissions", nav) }
    entry<Route.SettingsBackground> { PlaceholderScreen("Background and battery", nav) }
}
