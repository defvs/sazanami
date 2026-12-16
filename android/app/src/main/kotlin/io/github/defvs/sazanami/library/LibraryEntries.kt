package io.github.defvs.sazanami.library

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route

/**
 * The library's screens (ui-lib). On wide screens the Library list and the page opened from it sit side by side
 * ([libraryListPane], [libraryDetailPane]). Files, Versions and Notes are tabs of the release page.
 */
fun EntryProviderScope<NavKey>.libraryEntries(nav: Navigator) {
    entry<Route.Library>(metadata = libraryListPane()) { LibraryScreen(nav) }
    entry<Route.Release>(metadata = libraryDetailPane()) { r -> ReleaseScreen(nav, r.id, ReleaseTab.Tracks) }
    entry<Route.ReleaseFiles>(metadata = libraryDetailPane()) { r -> ReleaseScreen(nav, r.id, ReleaseTab.Files) }
    entry<Route.ReleaseVersions>(metadata = libraryDetailPane()) { r -> ReleaseScreen(nav, r.id, ReleaseTab.Versions) }
    entry<Route.ReleaseNotes>(metadata = libraryDetailPane()) { r -> ReleaseScreen(nav, r.id, ReleaseTab.Notes) }
    entry<Route.Artist>(metadata = libraryDetailPane()) { r -> ArtistScreen(nav, r.name) }
    entry<Route.User>(metadata = libraryDetailPane()) { r -> UserScreen(nav, r.key) }
}
