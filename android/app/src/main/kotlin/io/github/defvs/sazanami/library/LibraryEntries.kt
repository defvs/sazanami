package io.github.defvs.sazanami.library

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderLink
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The library's screens (ui-lib). */
fun EntryProviderScope<NavKey>.libraryEntries(nav: Navigator) {
    entry<Route.Library> { LibraryScreen(nav) }
    entry<Route.Release> { r ->
        PlaceholderScreen("Release", nav, listOf("id" to r.id)) {
            PlaceholderLink("Files") { nav.navigate(Route.ReleaseFiles(r.id)) }
            PlaceholderLink("Versions") { nav.navigate(Route.ReleaseVersions(r.id)) }
            PlaceholderLink("Notes") { nav.navigate(Route.ReleaseNotes(r.id)) }
            PlaceholderLink("Download") { nav.navigate(Route.DownloadPage(r.id)) }
        }
    }
    entry<Route.ReleaseFiles> { r -> PlaceholderScreen("Files", nav, listOf("release" to r.id)) }
    entry<Route.ReleaseVersions> { r -> PlaceholderScreen("Versions", nav, listOf("release" to r.id)) }
    entry<Route.ReleaseNotes> { r -> PlaceholderScreen("Notes", nav, listOf("release" to r.id)) }
    entry<Route.Artist> { r -> PlaceholderScreen(r.name, nav, listOf("artist" to r.name)) }
    entry<Route.User> { r -> PlaceholderScreen("User", nav, listOf("identity" to r.key)) }
}
