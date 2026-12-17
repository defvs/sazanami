package io.github.defvs.sazanami.groups

import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.scene.DialogSceneStrategy
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route

/** The groups' screens (ui-set): the list, a group's page, and the New group, Join and Invite prompts (dialogs). */
fun EntryProviderScope<NavKey>.groupsEntries(nav: Navigator) {
    entry<Route.Groups> { GroupsPane(nav) }
    entry<Route.Group> { r -> GroupPage(nav, r.id) }
    entry<Route.GroupNew>(metadata = DialogSceneStrategy.dialog()) { GroupNewDialog(nav) }
    entry<Route.GroupJoin>(metadata = DialogSceneStrategy.dialog()) { r -> GroupJoinDialog(nav, r.link) }
    entry<Route.GroupInvite>(metadata = DialogSceneStrategy.dialog()) { r -> GroupInviteDialog(nav, r.id) }
}
