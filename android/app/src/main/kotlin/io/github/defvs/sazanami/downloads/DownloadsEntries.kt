package io.github.defvs.sazanami.downloads

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The downloads' screens (ui-dl). */
fun EntryProviderScope<NavKey>.downloadsEntries(nav: Navigator) {
    entry<Route.Downloads> { PlaceholderScreen("Downloads", nav) }
    entry<Route.DownloadJob> { r -> PlaceholderScreen("Download", nav, listOf("job" to r.id)) }
    entry<Route.DownloadPage> { r -> PlaceholderScreen("Download", nav, listOf("release" to r.release)) }
    entry<Route.Import> { PlaceholderScreen("Import", nav) }
    entry<Route.SetupRips> { PlaceholderScreen("Rips", nav) }
}
