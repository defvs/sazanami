package io.github.defvs.sazanami.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Backup
import androidx.compose.material.icons.outlined.BatteryChargingFull
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.backup.BackupStatus
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.groups.GroupsAnswer
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route

/** The settings' screens (ui-set; Background and battery: platform). */
fun EntryProviderScope<NavKey>.settingsEntries(nav: Navigator) {
    entry<Route.Settings> { SettingsIndex(nav) }
    entry<Route.SettingsFolders> { FoldersPane(nav) }
    entry<Route.SettingsFollows> { FollowsPane(nav) }
    entry<Route.SettingsIdentity> { IdentityPane(nav) }
    entry<Route.SettingsProfile> { ProfilePage(nav, null) }
    entry<ProfileOf> { r -> ProfilePage(nav, r.key) }
    entry<Route.SettingsAddIdentity> {
        // The steps are full screen (their own route); this one only leads there.
        LaunchedEffect(Unit) { nav.replace(AddIdentitySteps) }
    }
    entry<AddIdentitySteps> { AddIdentityFlow(nav) }
    // A device is revoked from its row in the identity pane.
    entry<Route.SettingsRevoke> { IdentityPane(nav) }
    entry<Route.SettingsNode> { NodePane(nav) }
    entry<Route.FollowLink> { r -> FollowsPane(nav, prefill = r.link, focus = true) }
}

/** The Settings tab: its panes, each with a line of what it holds. */
@Composable
private fun SettingsIndex(nav: Navigator) {
    val api = LocalAppServices.current.api
    val library = rememberPolled(everyMs = 0) { api.get<LibraryAnswer>("/api/library") }
    val follows = rememberPolled(everyMs = 0) { Follows.list(api) }
    val groups = rememberPolled(everyMs = 0) { api.get<GroupsAnswer>("/api/groups") }
    val ids = rememberPolled(everyMs = 0) { api.get<IdentitiesAnswer>("/api/identities") }
    val backup = rememberPolled(everyMs = 0) { api.get<BackupStatus>("/api/backup") }
    Scaffold(topBar = { SznTopBar(stringResource(R.string.set_settings), nav) }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            val folders = library.value?.folders?.size
            SettingsRow(
                Icons.Outlined.Folder,
                stringResource(R.string.set_folders),
                folders?.let { pluralStringResource(R.plurals.set_folders_n, it, it) },
            ) { nav.navigate(Route.SettingsFolders) }
            val f = follows.value
            SettingsRow(
                Icons.Outlined.VerifiedUser,
                stringResource(R.string.set_follows),
                f?.let { stringResource(R.string.set_follows_line, Fmt.count(it.following.size.toLong()), Fmt.count(it.own.trusts.size.toLong())) },
            ) { nav.navigate(Route.SettingsFollows) }
            val g = groups.value?.groups?.size
            SettingsRow(
                Icons.Outlined.Groups,
                stringResource(R.string.grp_groups),
                g?.let { if (it == 0) stringResource(R.string.grp_none_short) else pluralStringResource(R.plurals.grp_groups_n, it, it) },
            ) { nav.navigate(Route.Groups) }
            val main = ids.value?.identities?.firstOrNull { it.main }
            val n = ids.value?.identities?.count { it.state != "revoked" } ?: 0
            SettingsRow(
                Icons.Outlined.Key,
                stringResource(R.string.set_identity),
                main?.let { if (n > 1) pluralStringResource(R.plurals.set_identity_line_more, n - 1, it.display, n - 1) else it.display },
            ) { nav.navigate(Route.SettingsIdentity) }
            val made = backup.value?.let { it.last ?: it.system?.last }
            SettingsRow(
                Icons.Outlined.Backup,
                stringResource(R.string.bak_backup),
                made?.let { stringResource(R.string.bak_index_line, Fmt.stamp(it.time)) },
            ) { nav.navigate(Route.SettingsBackup) }
            SettingsRow(Icons.Outlined.Settings, stringResource(R.string.set_node), stringResource(R.string.set_node_line)) {
                nav.navigate(Route.SettingsNode)
            }
            SettingsRow(
                Icons.Outlined.BatteryChargingFull,
                stringResource(R.string.set_background),
                stringResource(R.string.set_background_line),
            ) { nav.navigate(Route.SettingsBackground) }
        }
    }
}

@Composable
private fun SettingsRow(icon: ImageVector, label: String, line: String?, onClick: () -> Unit) {
    ListItem(
        supportingContent = line?.let { { Text(it) } },
        leadingContent = { Icon(icon, contentDescription = null) },
        modifier = Modifier.clickable(onClick = onClick),
    ) { Text(label) }
}
