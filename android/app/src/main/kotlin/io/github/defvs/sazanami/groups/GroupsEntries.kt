package io.github.defvs.sazanami.groups

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderLink
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The groups' screens (ui-set). */
fun EntryProviderScope<NavKey>.groupsEntries(nav: Navigator) {
    entry<Route.Groups> {
        PlaceholderScreen("Groups", nav) {
            PlaceholderLink("New group") { nav.navigate(Route.GroupNew) }
            PlaceholderLink("Join group") { nav.navigate(Route.GroupJoin()) }
        }
    }
    entry<Route.Group> { r ->
        PlaceholderScreen("Group", nav, listOf("group" to r.id)) {
            PlaceholderLink("Invite") { nav.navigate(Route.GroupInvite(r.id)) }
        }
    }
    entry<Route.GroupNew> { PlaceholderScreen("New group", nav) }
    entry<Route.GroupJoin> { r -> PlaceholderScreen("Join group", nav, listOfNotNull(r.link.ifEmpty { null }?.let { "link" to it })) }
    entry<Route.GroupInvite> { r -> PlaceholderScreen("Invite", nav, listOf("group" to r.id)) }
}
