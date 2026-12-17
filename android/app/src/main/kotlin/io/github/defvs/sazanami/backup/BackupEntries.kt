package io.github.defvs.sazanami.backup

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Scaffold
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.serialization.Serializable

/** The backup screens: Settings, Backup; a restore from there; the first start's restore step. */
fun EntryProviderScope<NavKey>.backupEntries(nav: Navigator) {
    entry<Route.SettingsBackup> { BackupPane(nav) }
    entry<BackupRestore> { r ->
        FullScreen { RestoreFlow(firstStart = false, uri = r.uri, onLeave = { nav.back() }, onDone = { nav.back() }) }
    }
    entry<Route.SetupRestore> {
        FullScreen {
            RestoreFlow(
                firstStart = true,
                uri = null,
                onLeave = { nav.replace(Route.SetupName) },
                onDone = { nav.replace(Route.SetupName) },
            )
        }
    }
}

/** A restore from Settings, full screen. [uri]: the backup file the user picked (a content URI, no secret). */
@Serializable
data class BackupRestore(val uri: String) : Route {
    override val fullScreen get() = true
}

@Composable
private fun FullScreen(content: @Composable () -> Unit) {
    Scaffold { padding ->
        Box(Modifier.padding(padding)) { content() }
    }
}
