package io.github.defvs.sazanami.review

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The review's screens and the text viewer (ui-dl). */
fun EntryProviderScope<NavKey>.reviewEntries(nav: Navigator) {
    entry<Route.Review> { r -> PlaceholderScreen("Review", nav, listOf("import" to r.id)) }
    entry<Route.Text> { r -> PlaceholderScreen(r.name, nav, listOf("blob" to r.hash)) }
}
