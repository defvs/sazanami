package io.github.defvs.sazanami.setup

import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.api.isSetUp
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.PlaceholderLink
import io.github.defvs.sazanami.nav.PlaceholderScreen
import io.github.defvs.sazanami.nav.Route

/**
 * The first start's screens (ui-set; Permissions: platform; Rips: ui-dl). The flow ends with [Navigator.finishSetup].
 */
fun EntryProviderScope<NavKey>.setupEntries(nav: Navigator) {
    entry<Route.SetupStart> {
        val state by LocalAppServices.current.node.state.collectAsStateWithLifecycle()
        PlaceholderScreen("Sazanami", nav) {
            PlaceholderLink("New identity") { nav.navigate(Route.SetupNew) }
            PlaceholderLink("I have an identity") { nav.navigate(Route.SetupHave) }
            if (state.isSetUp) PlaceholderLink("Done") { nav.finishSetup() }
        }
    }
    entry<Route.SetupNew> { PlaceholderScreen("New identity", nav) }
    entry<Route.SetupWords> { PlaceholderScreen("Recovery words", nav) }
    entry<Route.SetupHave> { PlaceholderScreen("I have an identity", nav) }
    entry<Route.SetupNode> { PlaceholderScreen("Node", nav) }
    entry<Route.SetupName> { PlaceholderScreen("Name", nav) }
    entry<Route.SetupFollow> { PlaceholderScreen("Follow", nav) }
    entry<Route.SetupMusic> { PlaceholderScreen("Music", nav) }
}
