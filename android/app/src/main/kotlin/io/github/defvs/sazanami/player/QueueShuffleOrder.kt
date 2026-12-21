package io.github.defvs.sazanami.player

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.source.ShuffleOrder
import kotlin.random.Random

/**
 * The play order in shuffle: a new queue starts with the track asked for, the others in random order; tracks
 * inserted at list index `i` play right after the track at `i - 1` (so "Play next", inserted after the current
 * track, plays next; "Add to queue" is inserted after the last track of the play order, see
 * [SessionPlayerController]); moved tracks keep their place in the play order. ExoPlayer's own order puts new
 * tracks at random places, the first one too. A queue resumed by the system takes the play order it had ([resuming]).
 */
@OptIn(UnstableApi::class)
class QueueShuffleOrder(
    /** List indices in play order. */
    private val shuffled: IntArray,
    private val random: Random = Random.Default,
    /** A saved queue's play order, for the queue set next when it is that queue (its length, its start). */
    private val resume: Resume? = null,
) : ShuffleOrder {
    /** A saved queue's play [order], set again from list index [start]. */
    class Resume(val order: IntArray, val start: Int)

    /** Play-order position of each list index. */
    private val position = IntArray(shuffled.size).also { p -> shuffled.forEachIndexed { i, v -> p[v] = i } }

    override fun getLength(): Int = shuffled.size

    override fun getNextIndex(index: Int): Int =
        position[index].let { p -> if (p + 1 < shuffled.size) shuffled[p + 1] else C.INDEX_UNSET }

    override fun getPreviousIndex(index: Int): Int =
        position[index].let { p -> if (p > 0) shuffled[p - 1] else C.INDEX_UNSET }

    override fun getLastIndex(): Int = if (shuffled.isEmpty()) C.INDEX_UNSET else shuffled.last()

    override fun getFirstIndex(): Int = if (shuffled.isEmpty()) C.INDEX_UNSET else shuffled.first()

    override fun cloneAndSet(insertionCount: Int, startIndex: Int): ShuffleOrder =
        if (resume != null && resume.order.size == insertionCount && resume.start == startIndex) {
            QueueShuffleOrder(resume.order, random)
        } else {
            QueueShuffleOrder(shuffle(insertionCount, startIndex, random), random)
        }

    override fun cloneAndInsert(insertionIndex: Int, insertionCount: Int): ShuffleOrder {
        if (shuffled.isEmpty()) return QueueShuffleOrder(shuffle(insertionCount, C.INDEX_UNSET, random), random)
        val after = if (insertionIndex > 0) position[insertionIndex - 1] + 1 else 0
        val out = IntArray(shuffled.size + insertionCount)
        var o = 0
        for (p in shuffled.indices) {
            if (p == after) repeat(insertionCount) { out[o++] = insertionIndex + it }
            val v = shuffled[p]
            out[o++] = if (v >= insertionIndex) v + insertionCount else v
        }
        if (after == shuffled.size) repeat(insertionCount) { out[o++] = insertionIndex + it }
        return QueueShuffleOrder(out, random)
    }

    override fun cloneAndRemove(indexFrom: Int, indexToExclusive: Int): ShuffleOrder {
        val n = indexToExclusive - indexFrom
        val out = shuffled.filter { it !in indexFrom until indexToExclusive }
            .map { if (it >= indexToExclusive) it - n else it }
        return QueueShuffleOrder(out.toIntArray(), random)
    }

    override fun cloneAndMove(indexFrom: Int, indexToExclusive: Int, newIndexFrom: Int): ShuffleOrder {
        // Where each list index goes: the list with the range taken out, then put back at newIndexFrom.
        val list = (0 until shuffled.size).toMutableList()
        val range = list.subList(indexFrom, indexToExclusive).toList()
        repeat(range.size) { list.removeAt(indexFrom) }
        list.addAll(newIndexFrom, range)
        val newIndex = IntArray(shuffled.size).also { m -> list.forEachIndexed { new, old -> m[old] = new } }
        return QueueShuffleOrder(IntArray(shuffled.size) { newIndex[shuffled[it]] }, random)
    }

    override fun cloneAndClear(): ShuffleOrder = QueueShuffleOrder(IntArray(0), random)

    /** The play order, for tests. */
    fun toList(): List<Int> = shuffled.toList()

    companion object {
        /** An empty order whose next queue, when it is [order]'s set from [start], plays in [order]. */
        fun resuming(order: List<Int>, start: Int, random: Random = Random.Default): QueueShuffleOrder =
            QueueShuffleOrder(IntArray(0), random, Resume(order.toIntArray(), start))

        /** [count] list indices in random order, [first] (when it is one of them) first. */
        fun shuffle(count: Int, first: Int, random: Random = Random.Default): IntArray {
            val rest = (0 until count).filter { it != first }.shuffled(random)
            return (if (first in 0 until count) listOf(first) + rest else rest).toIntArray()
        }
    }
}
