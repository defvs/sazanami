package io.github.defvs.sazanami.settings

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.BatteryChargingFull
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderLink
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/** The settings' screens (ui-set; Background and battery: platform). */
fun EntryProviderScope<NavKey>.settingsEntries(nav: Navigator) {
    entry<Route.Settings> { SettingsIndex(nav) }
    entry<Route.SettingsFolders> { PlaceholderScreen("Library folders", nav) }
    entry<Route.SettingsFollows> { PlaceholderScreen("Following and trusts", nav) }
    entry<Route.SettingsIdentity> {
        PlaceholderScreen("Identity", nav) {
            PlaceholderLink("Profile") { nav.navigate(Route.SettingsProfile) }
            PlaceholderLink("Add an identity") { nav.navigate(Route.SettingsAddIdentity) }
            PlaceholderLink("Revoke a device") { nav.navigate(Route.SettingsRevoke) }
        }
    }
    entry<Route.SettingsProfile> { PlaceholderScreen("Profile", nav) }
    entry<Route.SettingsAddIdentity> { PlaceholderScreen("Add an identity", nav) }
    entry<Route.SettingsRevoke> { PlaceholderScreen("Revoke a device", nav) }
    entry<Route.SettingsNode> { PlaceholderScreen("Node and app", nav) }
    entry<Route.FollowLink> { r ->
        PlaceholderScreen("Follow by link", nav, listOfNotNull(r.link.ifEmpty { null }?.let { "link" to it }))
    }
}

/** The Settings tab: its panes (placeholder rows, no summaries yet). */
@Composable
private fun SettingsIndex(nav: Navigator) {
    PlaceholderScreen("Settings", nav) {
        SettingsRow(Icons.Outlined.Folder, "Library folders") { nav.navigate(Route.SettingsFolders) }
        SettingsRow(Icons.Outlined.VerifiedUser, "Following and trusts") { nav.navigate(Route.SettingsFollows) }
        SettingsRow(Icons.Outlined.Groups, "Groups") { nav.navigate(Route.Groups) }
        SettingsRow(Icons.Outlined.Key, "Identity") { nav.navigate(Route.SettingsIdentity) }
        SettingsRow(Icons.Outlined.Settings, "Node and app") { nav.navigate(Route.SettingsNode) }
        SettingsRow(Icons.Outlined.BatteryChargingFull, "Background and battery") {
            nav.navigate(Route.SettingsBackground)
        }
    }
}

@Composable
private fun SettingsRow(icon: ImageVector, label: String, onClick: () -> Unit) {
    ListItem(onClick = onClick, leadingContent = { Icon(icon, contentDescription = null) }) { Text(label) }
}
