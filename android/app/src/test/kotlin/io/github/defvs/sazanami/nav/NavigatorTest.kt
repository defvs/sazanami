package io.github.defvs.sazanami.nav

import androidx.compose.runtime.mutableStateOf
import androidx.navigation3.runtime.NavBackStack
import androidx.navigation3.runtime.NavKey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NavigatorTest {
    private fun navigator() = Navigator(
        Tab.entries.associateWith { NavBackStack<NavKey>(it.root) },
        NavBackStack(Route.SetupStart),
        mutableStateOf(Tab.Start),
        mutableStateOf(false),
    )

    @Test
    fun navigatePushesOntoTheTabOnScreen() {
        val nav = navigator()
        nav.navigate(Route.Release("r1"))
        nav.navigate(Route.Artist("A"))
        assertEquals(listOf(Route.Library, Route.Release("r1"), Route.Artist("A")), nav.stack(Tab.Library))
        assertEquals(Route.Artist("A"), nav.top)
        assertTrue(nav.canPop)
    }

    @Test
    fun eachTabKeepsItsStack() {
        val nav = navigator()
        nav.navigate(Route.Release("r1"))
        nav.navigate(Route.Downloads)
        assertEquals(Tab.Downloads, nav.currentTab)
        nav.navigate(Route.DownloadJob("j"))
        nav.selectTab(Tab.Library)
        assertEquals(Route.Release("r1"), nav.top)
        nav.selectTab(Tab.Downloads)
        assertEquals(Route.DownloadJob("j"), nav.top)
    }

    @Test
    fun selectingTheTabOnScreenGoesToItsFirstScreen() {
        val nav = navigator()
        nav.navigate(Route.Release("r1"))
        nav.navigate(Route.ReleaseFiles("r1"))
        nav.selectTab(Tab.Library)
        assertEquals(listOf<NavKey>(Route.Library), nav.stack(Tab.Library))
    }

    @Test
    fun backPopsThenGoesToTheStartTabThenStops() {
        val nav = navigator()
        nav.selectTab(Tab.Settings)
        nav.navigate(Route.SettingsIdentity)
        assertTrue(nav.back())
        assertEquals(Route.Settings, nav.top)
        assertTrue(nav.canGoBack)
        assertFalse(nav.canPop)
        assertTrue(nav.back())
        assertEquals(Tab.Library, nav.currentTab)
        assertFalse(nav.canGoBack)
        assertFalse(nav.back())
    }

    @Test
    fun replaceAndPopTo() {
        val nav = navigator()
        nav.navigate(Route.Release("r1"))
        nav.navigate(Route.ReleaseFiles("r1"))
        nav.replace(Route.ReleaseNotes("r1"))
        assertEquals(Route.ReleaseNotes("r1"), nav.top)
        assertTrue(nav.popTo(Route.Release("r1")))
        assertEquals(Route.Release("r1"), nav.top)
        assertFalse(nav.popTo(Route.Artist("nobody")))
    }

    @Test
    fun revealOpensInTheRoutesHomeTabOnce() {
        val nav = navigator()
        nav.reveal(Route.Group("g"))
        assertEquals(Tab.Settings, nav.currentTab)
        assertEquals(Route.Group("g"), nav.top)
        nav.reveal(Route.Group("g"))
        assertEquals(2, nav.stack(Tab.Settings).size)
        nav.reveal(Route.Downloads)
        assertEquals(Tab.Downloads, nav.currentTab)
        assertEquals(1, nav.stack(Tab.Downloads).size)
    }

    @Test
    fun theSetupFlowHasItsOwnStack() {
        val nav = navigator()
        nav.navigate(Route.Release("r1"))
        nav.startSetup()
        assertTrue(nav.inSetup)
        assertEquals(Route.SetupStart, nav.top)
        nav.navigate(Route.SetupNew)
        nav.navigate(Route.Library) // a tab's root is just a screen inside the setup flow
        assertEquals(Route.Library, nav.top)
        nav.reveal(Route.Group("g")) // nothing from outside while setting up
        assertEquals(Route.Library, nav.top)
        assertTrue(nav.back())
        assertEquals(Route.SetupNew, nav.top)
        nav.finishSetup()
        assertFalse(nav.inSetup)
        assertEquals(Route.Library, nav.top)
        assertEquals(1, nav.stack(Tab.Library).size)
    }

    @Test
    fun routesSaySoWhenFullScreen() {
        assertTrue(Route.Player.fullScreen)
        assertTrue(Route.SetupStart.fullScreen)
        assertFalse(Route.Release("r").fullScreen)
        assertEquals(Tab.Downloads, Route.DownloadJob("j").home)
    }
}
