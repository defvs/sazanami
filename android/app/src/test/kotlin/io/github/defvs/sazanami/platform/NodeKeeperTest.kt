package io.github.defvs.sazanami.platform

import android.app.Application
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class NodeKeeperTest {
    private class Counts {
        var starts = 0
        var stops = 0
    }

    private fun TestScope.keeper(c: Counts): NodeKeeper =
        NodeKeeper({ c.starts++ }, { c.stops++ }, backgroundScope).also { it.install() }

    @Test
    fun startsOnFirstHoldAndStopsAfterTheGrace() = runTest {
        val c = Counts()
        val k = keeper(c)
        runCurrent()
        // No hold at first: the node is stopped after the grace (nothing ran it).
        advanceTimeBy(NodeKeeper.GRACE.inWholeMilliseconds + 1)
        assertEquals(0, c.starts)
        val stopsBefore = c.stops
        k.hold(Hold.VISIBLE)
        runCurrent()
        assertEquals(1, c.starts)
        k.hold(Hold.SHARING)
        runCurrent()
        k.release(Hold.VISIBLE)
        runCurrent()
        // Still held by sharing.
        advanceTimeBy(NodeKeeper.GRACE.inWholeMilliseconds + 1)
        assertEquals(stopsBefore, c.stops)
        k.release(Hold.SHARING)
        runCurrent()
        advanceTimeBy(NodeKeeper.GRACE.inWholeMilliseconds - 1)
        assertEquals(stopsBefore, c.stops)
        advanceTimeBy(2)
        assertEquals(stopsBefore + 1, c.stops)
    }

    @Test
    fun aQuickReturnDoesNotStopTheNode() = runTest {
        val c = Counts()
        val k = keeper(c)
        k.hold(Hold.VISIBLE)
        runCurrent()
        val stops = c.stops
        k.release(Hold.VISIBLE)
        runCurrent()
        advanceTimeBy(NodeKeeper.GRACE.inWholeMilliseconds / 2)
        k.hold(Hold.VISIBLE)
        runCurrent()
        advanceTimeBy(NodeKeeper.GRACE.inWholeMilliseconds * 2)
        assertEquals(stops, c.stops)
        assertEquals(true, k.holds(Hold.VISIBLE))
    }

    @Test
    fun stopAllDropsEveryHold() = runTest {
        val c = Counts()
        val k = keeper(c)
        k.hold(Hold.VISIBLE)
        k.hold(Hold.DOWNLOADS)
        runCurrent()
        val stops = c.stops
        k.stopAll()
        assertEquals(stops + 1, c.stops)
        assertEquals(emptySet<String>(), k.held.value)
    }
}
