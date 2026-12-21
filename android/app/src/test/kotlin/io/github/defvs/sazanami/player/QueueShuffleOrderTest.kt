package io.github.defvs.sazanami.player

import androidx.media3.common.C
import org.junit.Assert.assertEquals
import org.junit.Test
import kotlin.random.Random

class QueueShuffleOrderTest {
    private fun order(vararg v: Int) = QueueShuffleOrder(v, Random(1))

    private fun QueueShuffleOrder.walk(): List<Int> {
        val out = mutableListOf<Int>()
        var i = firstIndex
        while (i != C.INDEX_UNSET) {
            out += i
            i = getNextIndex(i)
        }
        return out
    }

    @Test
    fun aNewQueueStartsWithTheTrackAskedFor() {
        repeat(20) { seed ->
            val o = QueueShuffleOrder(IntArray(0), Random(seed)).cloneAndSet(10, 7) as QueueShuffleOrder
            assertEquals(7, o.firstIndex)
            assertEquals((0 until 10).toList(), o.toList().sorted())
            assertEquals(o.toList(), o.walk())
        }
    }

    @Test
    fun walksBothWays() {
        val o = order(2, 0, 3, 1)
        assertEquals(listOf(2, 0, 3, 1), o.walk())
        assertEquals(3, o.getPreviousIndex(1))
        assertEquals(C.INDEX_UNSET, o.getPreviousIndex(2))
        assertEquals(1, o.lastIndex)
    }

    @Test
    fun insertedTracksPlayAfterTheOneBeforeThem() {
        // Play order 2 0 3 1; two tracks inserted at list index 3 (after track 2): 2, 3, 4, 0, 5, 1.
        val o = order(2, 0, 3, 1).cloneAndInsert(3, 2) as QueueShuffleOrder
        assertEquals(listOf(2, 3, 4, 0, 5, 1), o.toList())
        // At the end of the list: after the list's last track (3, third in play order).
        assertEquals(listOf(2, 0, 3, 4, 1), (order(2, 0, 3, 1).cloneAndInsert(4, 1) as QueueShuffleOrder).toList())
        // Add to queue in shuffle inserts after the last track of the play order (1): it plays last.
        assertEquals(listOf(3, 0, 4, 1, 2), (order(2, 0, 3, 1).cloneAndInsert(2, 1) as QueueShuffleOrder).toList())
        // At the start of the list: first.
        assertEquals(listOf(0, 3, 1, 4, 2), (order(2, 0, 3, 1).cloneAndInsert(0, 1) as QueueShuffleOrder).toList())
    }

    @Test
    fun removedTracksLeaveTheOrder() {
        // 1 and 2 removed; 3 becomes 1.
        assertEquals(listOf(0, 1), (order(2, 0, 3, 1).cloneAndRemove(1, 3) as QueueShuffleOrder).toList())
        assertEquals(0, order(0).cloneAndRemove(0, 1).length)
    }

    @Test
    fun movedTracksKeepTheirPlaceInThePlayOrder() {
        // List a b c d (0 1 2 3), play order c a d b. Move a (0) to the end: list b c d a.
        val o = order(2, 0, 3, 1).cloneAndMove(0, 1, 3) as QueueShuffleOrder
        // c is now 1, a 3, d 2, b 0: the play order c a d b is 1 3 2 0.
        assertEquals(listOf(1, 3, 2, 0), o.toList())
    }

    /** APPS-32: a queue resumed by the system plays in the order it had; any other queue starts afresh. */
    @Test
    fun aResumedQueueKeepsItsOrder() {
        val saved = listOf(5, 2, 7, 0, 3, 6, 1, 4)
        val resumed = QueueShuffleOrder.resuming(saved, 0, Random(1))
        assertEquals(0, resumed.length)
        assertEquals(saved, (resumed.cloneAndSet(8, 0) as QueueShuffleOrder).toList())
        // Another queue: another length, or played from another track.
        assertEquals(3, resumed.cloneAndSet(9, 3).firstIndex)
        assertEquals(9, resumed.cloneAndSet(9, 3).length)
        assertEquals(4, resumed.cloneAndSet(8, 4).firstIndex)
        // Taken once: the queue set after it is shuffled anew.
        val next = (resumed.cloneAndSet(8, 0) as QueueShuffleOrder).cloneAndClear().cloneAndSet(8, 0) as QueueShuffleOrder
        assertEquals(0, next.firstIndex)
    }

    @Test
    fun clearing() {
        assertEquals(0, order(1, 0).cloneAndClear().length)
        assertEquals(C.INDEX_UNSET, order().firstIndex)
    }
}
