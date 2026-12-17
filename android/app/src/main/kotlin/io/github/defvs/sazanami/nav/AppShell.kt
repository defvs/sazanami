package io.github.defvs.sazanami.nav

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteItem
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.adaptive.navigationsuite.rememberNavigationSuiteScaffoldState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.navigation3.rememberViewModelStoreNavEntryDecorator
import androidx.navigation3.runtime.NavEntry
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.runtime.rememberDecoratedNavEntries
import androidx.navigation3.runtime.rememberSaveableStateHolderNavEntryDecorator
import androidx.navigation3.scene.DialogSceneStrategy
import androidx.navigation3.scene.SceneStrategy
import androidx.navigation3.ui.NavDisplay
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.library.rememberLibraryScenes
import io.github.defvs.sazanami.platform.PlatformOverlays
import io.github.defvs.sazanami.player.MiniPlayer

/**
 * The app's shell: the setup flow while the node has no identity (the gate), else the tabs in the adaptive
 * navigation suite (a bar on phones, a rail on tablets) with the mini player above the bar.
 */
@Composable
fun AppShell(services: AppServices, navigator: Navigator = rememberNavigator()) {
    val nodeState by services.node.state.collectAsStateWithLifecycle()
    val noIdentity = nodeState is NodeState.NoNode

    // The gate: a node with no identity goes to the setup flow (and stays there until the flow finishes it).
    LaunchedEffect(noIdentity) {
        if (noIdentity) navigator.startSetup()
    }
    LaunchedEffect(navigator) {
        services.navRequests.requests.collect { navigator.handle(it) }
    }

    CompositionLocalProvider(LocalNavigator provides navigator, LocalAppServices provides services) {
        val provider = remember(navigator) {
            entryProvider<NavKey>(fallback = { key -> NavEntry(key) { UnknownRoute(key, navigator) } }) {
                appEntries(navigator)
            }
        }
        val start = rememberStackEntries(navigator.stack(Tab.Start), provider)
        val tabs = Tab.entries.filter { it != Tab.Start }.associateWith { tab ->
            rememberStackEntries(navigator.stack(tab), provider)
        }
        val setup = rememberStackEntries(navigator.setupStack, provider)
        val strategies = appSceneStrategies()

        if (noIdentity || navigator.inSetup) {
            NavDisplay(
                entries = setup,
                modifier = Modifier.fillMaxSize(),
                sceneStrategies = strategies,
                onBack = { navigator.back() },
            )
            return@CompositionLocalProvider
        }

        val shown = if (navigator.currentTab == Tab.Start) start else start + tabs.getValue(navigator.currentTab)
        val fullScreen = (navigator.top as? Route)?.fullScreen == true
        val playing by services.player.state.collectAsStateWithLifecycle()
        // While the mini player shows it takes the bottom inset (the taskbar on tablets), so the screens above it
        // must not pad for it again.
        val miniPlayer = !fullScreen && playing.active
        val suite = rememberNavigationSuiteScaffoldState()
        LaunchedEffect(fullScreen) {
            if (fullScreen) suite.hide() else suite.show()
        }
        NavigationSuiteScaffold(
            navigationItems = {
                Tab.entries.forEach { tab ->
                    val selected = tab == navigator.currentTab
                    NavigationSuiteItem(
                        selected = selected,
                        onClick = { navigator.selectTab(tab) },
                        icon = { Icon(if (selected) tab.selectedIcon else tab.icon, contentDescription = null) },
                        label = { Text(stringResource(tab.label)) },
                    )
                }
            },
            state = suite,
        ) {
            Column(Modifier.fillMaxSize()) {
                val above = if (miniPlayer) {
                    Modifier.consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom))
                } else {
                    Modifier
                }
                Box(Modifier.weight(1f).then(above)) {
                    NavDisplay(
                        entries = shown,
                        modifier = Modifier.fillMaxSize(),
                        sceneStrategies = strategies,
                        onBack = { navigator.back() },
                    )
                }
                if (!fullScreen) MiniPlayer(navigator)
            }
        }
        PlatformOverlays(navigator)
    }
}

/**
 * How entries are laid out: dialogs (entries with `DialogSceneStrategy.dialog()` metadata), else one pane. Areas
 * with a two-pane tablet layout add their strategy here, before the dialogs (append only).
 */
@Composable
private fun appSceneStrategies(): List<SceneStrategy<NavKey>> {
    val library = rememberLibraryScenes()
    return remember(library) { listOf(library, DialogSceneStrategy()) }
}

/** A stack's entries, each with its own saved state and ViewModels. */
@Composable
private fun rememberStackEntries(stack: List<NavKey>, provider: (NavKey) -> NavEntry<NavKey>): List<NavEntry<NavKey>> =
    rememberDecoratedNavEntries(
        stack,
        listOf(rememberSaveableStateHolderNavEntryDecorator(), rememberViewModelStoreNavEntryDecorator()),
        provider,
    )
