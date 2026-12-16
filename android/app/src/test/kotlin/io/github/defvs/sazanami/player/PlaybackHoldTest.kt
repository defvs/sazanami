package io.github.defvs.sazanami.player

import androidx.media3.common.Player
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PlaybackHoldTest {
    private class Counts {
        var holds = 0
        var releases = 0
    }

    private fun TestScope.hold(c: Counts) = PlaybackHold({ c.holds++ }, { c.releases++ }, backgroundScope)

    private val pause = PlaybackHold.PAUSED_HOLD_MS

    @Test
    fun playingAndBufferingHoldOnce() = runTest {
        val c = Counts()
        val h = hold(c)
        h.update(playWhenReady = true, state = Player.STATE_BUFFERING)
        h.update(playWhenReady = true, state = Player.STATE_READY)
        h.update(playWhenReady = true, state = Player.STATE_BUFFERING)
        assertTrue(h.holding)
        assertEquals(1, c.holds)
        assertEquals(0, c.releases)
    }

    @Test
    fun aPauseKeepsTheNodeAMinute() = runTest {
        val c = Counts()
        val h = hold(c)
        h.update(true, Player.STATE_READY)
        h.update(false, Player.STATE_READY)
        runCurrent()
        advanceTimeBy(pause - 1)
        assertTrue(h.holding)
        assertEquals(0, c.releases)
        // Seeking while paused does not start the minute again.
        h.update(false, Player.STATE_BUFFERING)
        advanceTimeBy(2)
        assertFalse(h.holding)
        assertEquals(1, c.releases)
    }

    @Test
    fun playWithinTheMinuteKeepsHolding() = runTest {
        val c = Counts()
        val h = hold(c)
        h.update(true, Player.STATE_READY)
        h.update(false, Player.STATE_READY)
        advanceTimeBy(pause / 2)
        h.update(true, Player.STATE_READY)
        advanceTimeBy(pause * 2)
        assertTrue(h.holding)
        assertEquals(1, c.holds)
        assertEquals(0, c.releases)
    }

    @Test
    fun endedStoppedOrFailedLetGoAtOnce() = runTest {
        for (state in listOf(Player.STATE_ENDED, Player.STATE_IDLE)) {
            val c = Counts()
            val h = hold(c)
            h.update(true, Player.STATE_READY)
            // playWhenReady stays true when the queue ends, after stop() and after an error.
            h.update(true, state)
            assertFalse(h.holding)
            assertEquals(1, c.releases)
        }
    }

    @Test
    fun pausedFromTheStartNeverHolds() = runTest {
        val c = Counts()
        val h = hold(c)
        h.update(false, Player.STATE_BUFFERING)
        h.update(false, Player.STATE_READY)
        advanceTimeBy(pause * 2)
        assertFalse(h.holding)
        assertEquals(0, c.holds)
        assertEquals(0, c.releases)
    }

    @Test
    fun letGoDropsAPendingMinute() = runTest {
        val c = Counts()
        val h = hold(c)
        h.update(true, Player.STATE_READY)
        h.update(false, Player.STATE_READY)
        h.letGo()
        assertEquals(1, c.releases)
        advanceTimeBy(pause * 2)
        assertEquals(1, c.releases)
        h.letGo()
        assertEquals(1, c.releases)
    }
}
