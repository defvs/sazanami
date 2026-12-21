package io.github.defvs.sazanami.library

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.navigation3.runtime.NavBackStack
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.nav.Tab
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Bug hunt (apps, lib): the release page. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntLibReleaseTest {
    @get:Rule
    val rule = createComposeRule()

    private fun answer(status: Int, text: String) =
        RawAnswer(status, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    /**
     * A network release's rip log, not held here: the Files tab opens the text page with the blob only, so the page
     * reads it locally and fails, where the review screen and the desktop fetch it from peers (APPS-12).
     */
    @Test
    fun aFileOfTheReleaseOpensWithItsReleaseAndPath() {
        val nav = Navigator(
            Tab.entries.associateWith { NavBackStack<NavKey>(it.root) },
            NavBackStack(Route.SetupStart),
            mutableStateOf(Tab.Start),
            mutableStateOf(false),
        )
        val page = ReleasePage(
            id = "rel1",
            title = "Tidewater Glass",
            files = listOf(FileRow(path = "CD1/rip.log", role = "log", size = 2048, blob = "b1", held = false)),
        )
        rule.setContent { MaterialTheme { LazyColumn { fileItems(page, nav) } } }
        rule.onNodeWithText("CD1/rip.log").performClick()
        assertEquals(Route.Text("b1", "CD1/rip.log", release = "rel1", path = "CD1/rip.log"), nav.top)
    }

    /**
     * A release page shown, then the release is gone (deleted here, its record dropped): reading it again fails,
     * and the page keeps showing the release with no word of it (APPS-37).
     */
    @Test
    fun aReleaseGoneOnAReloadShowsTheNodesError() = runBlocking {
        var gone = false
        val transport = ApiTransport { _, _, _, _ ->
            if (gone) {
                answer(404, """{"error":"no such release"}""")
            } else {
                answer(200, """{"id":"r1","title":"Tidewater Glass"}""")
            }
        }
        val model = ReleaseModel(SznApi(transport, io = Dispatchers.Unconfined), "r1", ReleaseTab.Tracks)
        model.load()
        assertEquals("Tidewater Glass", model.page?.title)
        assertEquals(null, model.error)
        gone = true
        model.load()
        assertEquals("no such release", model.error)
        gone = false
        model.load()
        assertEquals(null, model.error)
    }
}
