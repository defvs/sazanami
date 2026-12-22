package io.github.defvs.sazanami.downloads

import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** The Downloads tab's list and the download page, against a fake node. */
@OptIn(ExperimentalCoroutinesApi::class)
class HuntDlDownloadsTest {
    private val main = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(main)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun ok(json: String) = RawAnswer(200, mapOf("content-type" to "application/json"), json.encodeToByteArray())

    private fun refused(why: String) = RawAnswer(503, mapOf("content-type" to "application/json"), """{"error":"$why"}""".encodeToByteArray())

    private fun pcm(c: Char) = c.toString().repeat(64)

    private fun release(id: String, title: String, track: Char) =
        """{"id":"$id","version":"v-$id","title":"$title","tracks":1,"discs":[{"n":1,"tracks":[{"pcm_id":"${pcm(track)}","n":1,"size":1000}]}]}"""

    private fun page(t: ApiTransport, io: kotlinx.coroutines.CoroutineDispatcher, single: String?, picks: List<Route.DownloadTracks.Pick>) =
        DownloadPageVm(SznApi(t, io = io), single, picks)

    /** The node's answers the page reads before Download. */
    private fun pageRead(path: String): String? = when {
        path == "/api/settings" -> """{"settings":{"download_dir":"/storage/emulated/0/Music"}}"""
        path == "/api/groups" -> """{"groups":[]}"""
        path == "/api/release/r1" -> release("r1", "One", 'a')
        path == "/api/release/r2" -> release("r2", "Two", 'b')
        path == "/api/name" -> """{"example":"x"}"""
        else -> null
    }

    /**
     * APPS-31. A read of the downloads that fails once (a busy node) empties the list for that poll, which drops the
     * rows the user had ticked; a failed read of the uploads hides the uploads for that poll.
     */
    @Test
    fun aFailedReadKeepsTheRowsShown() = runTest(main) {
        var downloadsFail = false
        var uploadsFail = false
        val t = ApiTransport { _, path, _, _ ->
            when (path) {
                "/api/downloads" -> if (downloadsFail) refused("busy") else ok(
                    """{"downloads":[{"id":1,"title":"One","state":"running"},{"id":2,"title":"Two","state":"paused"}]}""",
                )
                "/api/uploads" -> if (uploadsFail) refused("busy") else ok("""{"uploads":[{"id":"u1","state":"uploading"}]}""")
                else -> ok("{}")
            }
        }
        val vm = DownloadsVm(SznApi(t, io = Dispatchers.Unconfined))
        vm.refresh()
        val all = listOf("d:1", "d:2", "u:u1")
        assertEquals(all, vm.rows.map { it.key })
        downloadsFail = true
        vm.refresh()
        assertEquals("a failed read of the downloads empties the list", all, vm.rows.map { it.key })
        downloadsFail = false
        uploadsFail = true
        vm.refresh()
        assertEquals("a failed read of the uploads hides them", all, vm.rows.map { it.key })
        uploadsFail = false
        vm.refresh()
        assertEquals(all, vm.rows.map { it.key })
    }

    /**
     * APPS-21, the download page. Download runs in the screen's scope: a rotation while `/api/get` runs cancels it once
     * the node has started the download, and `busy` stays true in the view model, which outlives the screen. The page
     * comes back with Download disabled for good.
     */
    @Test
    fun aStartCutShortDoesNotLeaveThePageBusy() = runTest(main) {
        var screen: Job? = null
        var gets = 0
        val t = ApiTransport { method, path, _, _ ->
            if (method == "POST" && path == "/api/get") {
                gets++
                // The activity is recreated while the node starts the download.
                screen?.cancel()
                ok("""{"job":1}""")
            } else {
                ok(pageRead(path) ?: "{}")
            }
        }
        val vm = page(t, StandardTestDispatcher(testScheduler), "r1", emptyList())
        advanceUntilIdle()
        assertTrue(vm.canStart)
        screen = launch { vm.start() }
        advanceUntilIdle()
        assertEquals(1, gets)
        assertFalse("the page is left busy", vm.busy)
    }

    /** APPS-21: the page starts its downloads in the view model, which a rotation leaves running; then it goes back. */
    @Test
    fun theDownloadStartsInTheViewModel() = runTest(main) {
        var gets = 0
        val t = ApiTransport { method, path, _, _ ->
            if (method == "POST" && path == "/api/get") {
                gets++
                ok("""{"job":1}""")
            } else {
                ok(pageRead(path) ?: "{}")
            }
        }
        val vm = page(t, StandardTestDispatcher(testScheduler), "r1", emptyList())
        advanceUntilIdle()
        vm.startHere()
        advanceUntilIdle()
        assertEquals(1, gets)
        assertTrue(vm.started)
        assertFalse(vm.busy)
        vm.leftPage()
        assertFalse(vm.started)
    }

    /**
     * APPS-30. Tracks of two releases: the node starts the first and refuses the second (no space). The page stays with
     * the error and both releases ticked; Download again asks for the first one a second time.
     */
    @Test
    fun downloadAgainAfterAPartFailureAsksOnlyForTheOthers() = runTest(main) {
        val asked = mutableListOf<String>()
        var refuseTwo = true
        val t = ApiTransport { method, path, body, _ ->
            if (method == "POST" && path == "/api/get") {
                val target = ApiJson.parseToJsonElement(body!!).jsonObject["target"]!!.jsonPrimitive.content
                asked += target
                if (target == "v-r2" && refuseTwo) refused("not enough space") else ok("""{"job":${asked.size}}""")
            } else {
                ok(pageRead(path) ?: "{}")
            }
        }
        val picks = listOf(Route.DownloadTracks.Pick("r1", pcm('a')), Route.DownloadTracks.Pick("r2", pcm('b')))
        val vm = page(t, Dispatchers.Unconfined, null, picks)
        advanceUntilIdle()
        assertFalse(vm.start())
        advanceUntilIdle()
        assertEquals(listOf("v-r1", "v-r2"), asked)
        refuseTwo = false
        assertTrue(vm.start())
        advanceUntilIdle()
        assertEquals("Download again asked for a release already started", listOf("v-r1", "v-r2", "v-r2"), asked)
    }
}
