package io.github.defvs.sazanami.backup

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Scaffold
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.settings.Follows
import io.github.defvs.sazanami.settings.Profile
import kotlinx.serialization.Serializable

/** The backup screens: Settings, Backup; a restore from there; the first start's restore step. */
fun EntryProviderScope<NavKey>.backupEntries(nav: Navigator) {
    entry<Route.SettingsBackup> { BackupPane(nav) }
    entry<BackupRestore> { r ->
        FullScreen { RestoreFlow(firstStart = false, uri = r.uri, onLeave = { nav.back() }, onDone = { nav.back() }) }
    }
    entry<Route.SetupRestore> {
        val services = LocalAppServices.current
        FullScreen {
            RestoreFlow(
                firstStart = true,
                uri = null,
                onLeave = {
                    services.backup.setupSteps = null
                    nav.replace(Route.SetupName)
                },
                onDone = {
                    // The steps whose content came back are left out (the name, the follows, the library folders).
                    val steps = setupStepsAfterRestore(services)
                    services.backup.setupSteps = steps
                    steps.after(Route.SetupRestore)?.let { nav.replace(it) } ?: nav.finishSetup()
                },
            )
        }
    }
}

/** The first start's steps after its restore, from the report and what the node has now. */
private suspend fun setupStepsAfterRestore(services: AppServices): SetupSteps {
    val r = services.backup.lastRestore.value ?: return SetupSteps.ALL
    services.backup.running()
    val named = !services.api.get<Profile?>("/api/profile").getOrNull()?.name.isNullOrBlank()
    val follows = Follows.list(services.api).getOrNull()?.following.orEmpty().size
    return r.setupSteps(named, follows)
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
