package io.github.defvs.sazanami.nav

import androidx.compose.animation.ContentTransform
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteItem
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.adaptive.navigationsuite.rememberNavigationSuiteScaffoldState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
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
import io.github.defvs.sazanami.player.PlayerSheet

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
        // The player is drawn over the shell (PlayerSheet), not as a screen of the stacks.
        val start = rememberStackEntries(navigator.stack(Tab.Start).withoutPlayer(), provider)
        val tabs = Tab.entries.filter { it != Tab.Start }.associateWith { tab ->
            rememberStackEntries(navigator.stack(tab).withoutPlayer(), provider)
        }
        val setup = rememberStackEntries(navigator.setupStack, provider)
        val strategies = appSceneStrategies()
        val motion = rememberPageMotion()

        if (noIdentity || navigator.inSetup) {
            NavDisplay(
                entries = setup,
                modifier = Modifier.fillMaxSize(),
                sceneStrategies = strategies,
                transitionSpec = { motion.forward },
                popTransitionSpec = { motion.backward },
                predictivePopTransitionSpec = { edge -> motion.predictiveBack(edge) },
                onBack = { navigator.back() },
            )
            return@CompositionLocalProvider
        }

        val shown = if (navigator.currentTab == Tab.Start) start else start + tabs.getValue(navigator.currentTab)
        val under = if (navigator.currentTab == Tab.Start) {
            navigator.stack(Tab.Start)
        } else {
            navigator.stack(Tab.Start) + navigator.stack(navigator.currentTab)
        }.lastOrNull { it != Route.Player }
        val fullScreen = (under as? Route)?.fullScreen == true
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
                        transitionSpec = { motion.forward },
                        popTransitionSpec = { motion.backward },
                        predictivePopTransitionSpec = { edge -> motion.predictiveBack(edge) },
                        onBack = { navigator.back() },
                    )
                }
                if (!fullScreen) MiniPlayer(navigator)
            }
        }
        PlayerSheet(open = navigator.top == Route.Player, nav = navigator)
        PlatformOverlays(navigator)
    }
}

private fun List<NavKey>.withoutPlayer(): List<NavKey> = filter { it != Route.Player }

/**
 * How entries are laid out: dialogs (entries with `DialogSceneStrategy.dialog()` metadata), else one pane. Areas
 * with a two-pane tablet layout add their strategy here, before the dialogs (append only).
 */
@Composable
private fun appSceneStrategies(): List<SceneStrategy<NavKey>> {
    val library = rememberLibraryScenes()
    return remember(library) { listOf(library, DialogSceneStrategy()) }
}

/**
 * Whether the screen composed here has a screen under it in its own stack (it shows an up arrow then). Unlike
 * [Navigator.canPop] it holds for each screen, also for one drawn under a predictive Back gesture before it is on top.
 */
val LocalCanPop = staticCompositionLocalOf { false }

/** A stack's entries, each with its own saved state and ViewModels, and its [LocalCanPop]. */
@Composable
private fun rememberStackEntries(stack: List<NavKey>, provider: (NavKey) -> NavEntry<NavKey>): List<NavEntry<NavKey>> =
    rememberDecoratedNavEntries(
        stack,
        listOf(rememberSaveableStateHolderNavEntryDecorator(), rememberViewModelStoreNavEntryDecorator()),
    ) { key ->
        val entry = provider(key)
        val canPop = stack.indexOf(key) > 0
        // A page is opaque, so that the one under it does not show through while they move.
        val page = entry.metadata.keys.none { it in DIALOG_KEYS }
        NavEntry(key, entry.contentKey, entry.metadata) {
            CompositionLocalProvider(LocalCanPop provides canPop) {
                if (page) {
                    Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) { entry.Content() }
                } else {
                    entry.Content()
                }
            }
        }
    }

private val DIALOG_KEYS = DialogSceneStrategy.dialog().keys

/**
 * How pages change: Material's shared axis (X) when a page opens or closes (both move 30 dp the way the stack goes,
 * the old page fading out before the new one fades in); under a predictive Back gesture the page on top follows the
 * finger off the screen, over the page under it, which comes in from a little to the side.
 */
private class PageMotion(private val shift: Int) {
    val forward: ContentTransform get() = sharedAxis(1)
    val backward: ContentTransform get() = sharedAxis(-1)

    fun predictiveBack(edge: Int): ContentTransform {
        val way = if (edge == EDGE_RIGHT) -1 else 1
        return slideInHorizontally(tween(DURATION_MS, easing = LinearEasing)) { -way * it / 4 } togetherWith
            slideOutHorizontally(tween(DURATION_MS, easing = LinearEasing)) { way * it }
    }

    private fun sharedAxis(way: Int): ContentTransform =
        (
            slideInHorizontally(tween(DURATION_MS, easing = FastOutSlowInEasing)) { way * shift } +
                fadeIn(tween(DURATION_MS - FADE_OUT_MS, delayMillis = FADE_OUT_MS, easing = LinearOutSlowInEasing))
            ) togetherWith (
            slideOutHorizontally(tween(DURATION_MS, easing = FastOutSlowInEasing)) { -way * shift } +
                fadeOut(tween(FADE_OUT_MS, easing = FastOutLinearInEasing))
            )

    private companion object {
        const val DURATION_MS = 300
        const val FADE_OUT_MS = 90

        /** A gesture from the right edge (`NavigationEvent.EDGE_RIGHT`): the page leaves to the left. */
        const val EDGE_RIGHT = 1
    }
}

@Composable
private fun rememberPageMotion(): PageMotion {
    val shift = with(LocalDensity.current) { 30.dp.roundToPx() }
    return remember(shift) { PageMotion(shift) }
}
