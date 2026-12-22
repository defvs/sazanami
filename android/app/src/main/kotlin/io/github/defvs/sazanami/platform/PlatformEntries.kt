package io.github.defvs.sazanami.platform

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.LocalCanPop
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.setup.nextSetupStep
import kotlinx.serialization.Serializable

/** The platform's screens (plat): the setup's Permissions step, Background and battery. */
fun EntryProviderScope<NavKey>.platformEntries(nav: Navigator) {
    entry<Route.SetupPermissions> {
        // Shown over the tabs (a node set up before), the step is shown once: Back is Skip there.
        val services = LocalAppServices.current
        val prefs = services.platform.prefs
        BackHandler(enabled = !nav.inSetup) {
            prefs.permissionsStepDone = true
            nav.back()
        }
        // The first step after a restore that left the name step out: no way back (as from the name step).
        BackHandler(enabled = nav.inSetup && services.backup.setupSteps?.name == false) {}
        // In the setup flow the next step is Follow (unless a restore brought the follows back); over the tabs it
        // goes back.
        PermissionsStep(onDone = {
            if (nav.inSetup) nav.nextSetupStep(services.backup.setupSteps, Route.SetupPermissions) else nav.back()
        })
    }
    entry<Route.SettingsBackground> { BackgroundSettings(nav) }
    entry<PlatformRoute.NetworkRestart> { NetworkRestartCheck(nav) }
}

/** Routes of the platform's own screens. */
object PlatformRoute {
    /**
     * The local network settings that take effect after a restart, with Restart: debug builds open it with the
     * intent extra `szn.plat` `restart` (until Settings › Node and app has them).
     */
    @Serializable data object NetworkRestart : Route
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun NetworkRestartCheck(nav: Navigator) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Network") },
                navigationIcon = {
                    if (LocalCanPop.current) {
                        IconButton(onClick = { nav.back() }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding),
        ) {
            RestartSettingSwitch("mdns", "Find peers on the local network (mDNS)")
            RestartSettingSwitch("upnp", "Map the port on the router (UPnP)")
            RestartSettingSwitch("relay_server", "Relay for other peers when reachable")
        }
    }
}
