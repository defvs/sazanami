package io.github.defvs.sazanami.downloads

import androidx.compose.ui.window.DialogProperties
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.scene.DialogSceneStrategy
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.review.SetupRipsScreen

/** The downloads' screens (ui-dl). */
fun EntryProviderScope<NavKey>.downloadsEntries(nav: Navigator) {
    entry<Route.Downloads> { DownloadsScreen(nav) }
    entry<Route.DownloadJob> { r -> JobScreen(nav, r.id) }
    entry<Route.DownloadPage> { r ->
        DownloadPageScreen(nav, r.release, r.tracks.map { Route.DownloadTracks.Pick(r.release, it) })
    }
    entry<Route.DownloadTracks> { r -> DownloadPageScreen(nav, null, r.tracks) }
    // A sheet over the screen it is opened from.
    entry<Route.Import>(metadata = DialogSceneStrategy.dialog(DialogProperties(usePlatformDefaultWidth = false))) {
        ImportSheet(nav)
    }
    entry<Route.SetupRips> { SetupRipsScreen(nav) }
}
