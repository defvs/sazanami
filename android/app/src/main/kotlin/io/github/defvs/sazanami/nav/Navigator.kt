package io.github.defvs.sazanami.nav

import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.navigation3.runtime.NavBackStack
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.runtime.rememberNavBackStack

/**
 * The app's navigation: one back stack per [Tab], and one for the setup flow. Screens get it as a parameter (from
 * their entry) or from [LocalNavigator].
 *
 * - [navigate] pushes a route onto the stack on screen (a tab's root selects that tab instead);
 * - [back] pops; from a tab's first screen it goes to the [Tab.Start] tab; it returns false when there is nothing
 *   to go back to (the system then leaves the app);
 * - [reveal] opens a route that comes from outside (a link, a notification) in its [Route.home] tab;
 * - [startSetup] and [finishSetup] switch between the setup flow and the tabs (the gate starts it for a node with
 *   no identity; the setup's last step finishes it).
 */
@Stable
class Navigator internal constructor(
    private val stacks: Map<Tab, NavBackStack<NavKey>>,
    internal val setupStack: NavBackStack<NavKey>,
    tab: MutableState<Tab>,
    inSetup: MutableState<Boolean>,
) {
    /** The tab on screen. */
    var currentTab: Tab by tab
        private set

    /** Whether the setup flow is on screen instead of the tabs. */
    var inSetup: Boolean by inSetup
        private set

    /** A tab's back stack (its first screen first). */
    fun stack(tab: Tab): List<NavKey> = stacks.getValue(tab)

    /** The stack on screen. */
    private val current: NavBackStack<NavKey>
        get() = if (inSetup) setupStack else stacks.getValue(currentTab)

    /** The route on screen. */
    val top: NavKey get() = current.last()

    /** Whether the stack on screen has a screen under the top one (screens read [LocalCanPop] for their up arrow). */
    val canPop: Boolean get() = current.size > 1

    /** Whether [back] goes somewhere within the app. */
    val canGoBack: Boolean
        get() = current.size > 1 || (!inSetup && currentTab != Tab.Start)

    /** Shows [tab]; selecting the tab on screen again goes back to its first screen. */
    fun selectTab(tab: Tab) {
        if (tab == currentTab) {
            val s = stacks.getValue(tab)
            while (s.size > 1) s.removeAt(s.lastIndex)
        }
        currentTab = tab
    }

    /** Opens [route] on top of the stack on screen (a tab's root: selects that tab). */
    fun navigate(route: Route) {
        val tab = Tab.entries.firstOrNull { it.root == route }
        if (tab != null && !inSetup) {
            selectTab(tab)
            return
        }
        current.add(route)
    }

    /** Replaces the route on screen by [route] (a step that should not come back on Back). */
    fun replace(route: Route) {
        val s = current
        if (s.size > 1) s[s.lastIndex] = route else s.add(route)
    }

    /** Pops routes until [route] is on top; false (and nothing popped) when it is not on the stack on screen. */
    fun popTo(route: Route): Boolean {
        val s = current
        val i = s.lastIndexOf(route)
        if (i < 0) return false
        while (s.lastIndex > i) s.removeAt(s.lastIndex)
        return true
    }

    /** Goes back one step; false when there is nowhere to go back to. */
    fun back(): Boolean {
        val s = current
        return when {
            s.size > 1 -> {
                s.removeAt(s.lastIndex)
                true
            }
            !inSetup && currentTab != Tab.Start -> {
                currentTab = Tab.Start
                true
            }
            else -> false
        }
    }

    /** Opens a route that comes from outside the app: in its [Route.home] tab, unless it is on screen already. */
    fun reveal(route: Route) {
        if (inSetup) return
        route.home?.let { currentTab = it }
        if (Tab.entries.any { it.root == route }) return
        if (current.lastOrNull() != route) current.add(route)
    }

    /** Shows the setup flow from its start (the gate calls it for a node with no identity). */
    fun startSetup() {
        if (inSetup) return
        setupStack.clear()
        setupStack.add(Route.SetupStart)
        inSetup = true
    }

    /** Leaves the setup flow for the tabs, on the [Tab.Start] tab's first screen. */
    fun finishSetup() {
        inSetup = false
        stacks.values.forEach { s -> while (s.size > 1) s.removeAt(s.lastIndex) }
        currentTab = Tab.Start
        setupStack.clear()
        setupStack.add(Route.SetupStart)
    }
}

/** The app's [Navigator], kept across configuration changes and process death. */
@Composable
fun rememberNavigator(): Navigator {
    val library = rememberNavBackStack(Tab.Library.root)
    val downloads = rememberNavBackStack(Tab.Downloads.root)
    val settings = rememberNavBackStack(Tab.Settings.root)
    val setup = rememberNavBackStack(Route.SetupStart)
    val tab = rememberSaveable { mutableStateOf(Tab.Start) }
    val inSetup = rememberSaveable { mutableStateOf(false) }
    return remember(library, downloads, settings, setup) {
        Navigator(
            mapOf(Tab.Library to library, Tab.Downloads to downloads, Tab.Settings to settings),
            setup,
            tab,
            inSetup,
        )
    }
}

/** The app's [Navigator], for screens that do not get it as a parameter. */
val LocalNavigator = staticCompositionLocalOf<Navigator> { error("no Navigator: inside the app's shell only") }
