package io.github.defvs.sazanami.library

import androidx.compose.runtime.mutableStateOf
import androidx.navigation3.runtime.NavBackStack
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.nav.Tab
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.serializer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Ignore
import org.junit.Test

/** Bug hunt (apps, lib): the library lists' keys and errors. */
class HuntLibTest {
    private fun answer(status: Int, text: String) =
        RawAnswer(status, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    /**
     * A release holding the same audio twice (two copies of a file in a folder, or the identical silent tracks some
     * CDs carry) has two track rows with the same `pcm_id` and release: `/api/browse?kind=tracks` lists both. The
     * Tracks tab, search and the artist page key their lazy items `"t:" + key`, so two equal keys crash the screen
     * ("Key ... was already used").
     */
    @Test
    @Ignore("hunt: APPS-4")
    fun twoTracksWithTheSameAudioOnOneReleaseHaveDifferentKeys() {
        val page = """{"items":[
            {"pcm_id":"silence4s","disc":1,"n":12,"title":"Track 12","release":{"id":"r1","title":"Hidden"}},
            {"pcm_id":"silence4s","disc":1,"n":13,"title":"Track 13","release":{"id":"r1","title":"Hidden"}}
        ],"total":2}"""
        val rows = ApiJson.decodeFromString(serializer<BrowsePage<TrackRow>>(), page).items
        assertNotEquals("t:" + rows[0].key, "t:" + rows[1].key)
    }

    /**
     * The first page fails (the node restarting), then the list is read again and comes: the error stays set, so the
     * list's tail still shows the red error under the good rows (until a later page loads, never when this was the
     * last page).
     */
    @Test
    @Ignore("hunt: APPS-29")
    fun aRefreshThatWorksClearsTheError() = runBlocking {
        var calls = 0
        val transport = ApiTransport { _, _, _, _ ->
            calls++
            if (calls == 1) {
                answer(503, """{"error":"the node is starting"}""")
            } else {
                answer(200, """{"items":[{"id":"r1","title":"Tidewater Glass"}],"total":1,"next":null}""")
            }
        }
        val pager = Pager(SznApi(transport, io = Dispatchers.Unconfined), serializer<BrowsePage<ReleaseRow>>(), 60) {}
        pager.reset("/api/browse?kind=releases")
        assertEquals("the node is starting", pager.error)
        pager.refresh()
        assertEquals(1, pager.items.size)
        assertEquals(null, pager.error)
    }

    /**
     * "Download 2 tracks…" with a track of two releases picked (the Tracks chip, search, an artist's tracks), or
     * "Download track" in a track's menu: the download page should ask for those tracks. It opens the first track's
     * release with all its tracks ticked instead (LibDownloads.openTracks), though the download page takes picks now
     * (Route.DownloadTracks).
     */
    @Test
    @Ignore("hunt: APPS-5")
    fun downloadingPickedTracksAsksForThoseTracks() {
        val nav = Navigator(
            Tab.entries.associateWith { NavBackStack<NavKey>(it.root) },
            NavBackStack(Route.SetupStart),
            mutableStateOf(Tab.Start),
            mutableStateOf(false),
        )
        val a = TrackRow(pcmId = "p1", n = 3, release = ShortRelease(id = "r1"))
        val b = TrackRow(pcmId = "p2", n = 7, release = ShortRelease(id = "r2"))
        LibDownloads.openTracks(nav, listOf(a, b))
        val asked = when (val top = nav.top) {
            is Route.DownloadTracks -> top.tracks.map { it.release to it.pcm }
            is Route.DownloadPage -> top.tracks.ifEmpty { listOf("(all)") }.map { top.release to it }
            else -> emptyList()
        }
        assertEquals(listOf("r1" to "p1", "r2" to "p2"), asked)
    }

    /**
     * The library's lists read a page at a time by offset. When the catalog changes between two pages (a scan adding
     * releases, a sync bringing records), the next page starts with rows already shown: the Pager appends them again,
     * and the grids, keyed `"r:" + id` (`"t:" + key`...), crash on the repeated key.
     */
    @Test
    @Ignore("hunt: APPS-3")
    fun aNextPageAfterTheCatalogChangedAddsNoRowTwice() = runBlocking {
        var catalog = listOf("b", "d", "f", "h")
        val transport = ApiTransport { _, path, _, _ ->
            val offset = Regex("offset=(\\d+)").find(path)!!.groupValues[1].toInt()
            val limit = Regex("limit=(\\d+)").find(path)!!.groupValues[1].toInt()
            val rows = catalog.drop(offset).take(limit).joinToString(",") { """{"id":"$it","title":"$it"}""" }
            val next = if (offset + limit < catalog.size) "${offset + limit}" else "null"
            answer(200, """{"items":[$rows],"total":${catalog.size},"next":$next}""")
        }
        val pager = Pager(SznApi(transport, io = Dispatchers.Unconfined), serializer<BrowsePage<ReleaseRow>>(), 2) {}
        pager.reset("/api/browse?kind=releases")
        assertEquals(listOf("b", "d"), pager.items.map { it.id })
        catalog = listOf("a", "b", "d", "f", "h") // a scan found "a"
        pager.more()
        val ids = pager.items.map { it.id }
        assertEquals(ids.distinct(), ids)
    }
}
