package io.github.defvs.sazanami.library

import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test

/** Bug hunt (apps, lib): the tracks picked in the library. */
@OptIn(ExperimentalCoroutinesApi::class)
class HuntLibPicksTest {
    private val main = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(main)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun answer(status: Int, text: String) =
        RawAnswer(status, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    private fun track(pcm: String, held: Boolean = false) =
        """{"pcm_id":"$pcm","n":1,"title":"$pcm","held":$held,"release":{"id":"r-$pcm","title":"R"}}"""

    /**
     * Tracks picked, then a search that no longer lists them (or a refresh where one is now held): the picks stay,
     * so the pick bar counts tracks that are not on screen, and "Download N tracks…" sends fewer than it says
     * (APPS-36).
     */
    @Test
    fun picksNoLongerListedAreDropped() = runTest(main) {
        var heldNow = false
        val transport = ApiTransport { _, path, _, _ ->
            val rows = if ("q=ferry" in path) {
                listOf(track("p2", held = heldNow))
            } else {
                listOf(track("p1"), track("p2"), track("p3"))
            }
            answer(200, """{"items":[${rows.joinToString(",")}],"total":${rows.size},"next":null}""")
        }
        val model = LibraryModel(SznApi(transport, io = Dispatchers.Unconfined), null)
        model.showCategory(Category.Tracks)
        advanceUntilIdle()
        assertEquals(3, model.tracks.items.size)
        model.startPicking(model.tracks.items[0])
        model.togglePick(model.tracks.items[1])
        model.togglePick(model.tracks.items[2])
        assertEquals(3, model.picked.size)

        model.changeQuery("ferry")
        advanceUntilIdle()
        assertEquals(listOf("p2"), model.tracks.items.map { it.pcmId })
        assertEquals(model.pickedInOrder().map { it.key }.toSet(), model.picked.keys.toSet())
        assertEquals(1, model.picked.size)

        // p2 downloaded meanwhile: held tracks cannot be picked.
        heldNow = true
        model.refresh()
        advanceUntilIdle()
        assertEquals(true, model.tracks.items.single().held)
        assertEquals(0, model.picked.size)
    }
}
