package io.github.defvs.sazanami.library

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class LibraryUiTest {
    @get:Rule
    val rule = createComposeRule()

    @Test
    fun thePickBarCountsAndDownloads() {
        var downloads = 0
        var all: Boolean? = null
        rule.setContent {
            MaterialTheme {
                TracksPickBar(picked = 3, pickable = 5, onAll = { all = it }, onCancel = {}, onPlay = {}, onDownload = { downloads++ })
            }
        }
        rule.onNodeWithText("Download 3 tracks…").assertIsEnabled().performClick()
        assertEquals(1, downloads)
        rule.onNodeWithText("All").performClick()
        assertEquals(true, all)
    }

    @Test
    fun nothingPickedCannotDownload() {
        rule.setContent {
            MaterialTheme { TracksPickBar(picked = 0, pickable = 5, onAll = {}, onCancel = {}, onPlay = {}, onDownload = {}) }
        }
        rule.onNodeWithText("Download…").assertIsNotEnabled()
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun aTapOnATrackTitlePlaysEvenJustAboveALink() {
        val t = TrackRow(pcmId = "p1", title = "Ferry Bell", artist = "Kumo", credits = listOf("Kumo"), release = ShortRelease(id = "r1", title = "Tidewater"))
        var played = 0
        val artists = mutableListOf<String>()
        rule.setContent {
            MaterialTheme { TrackItem(t, onClick = { played++ }, onLongClick = {}, onArtist = { artists += it }, onRelease = {}) }
        }
        // The title's lower edge, over the start of "Kumo" in the line below.
        rule.onNodeWithText("Ferry Bell", useUnmergedTree = true).performTouchInput { click(Offset(4f, height - 2f)) }
        assertEquals(1, played)
        assertEquals(emptyList<String>(), artists)
        rule.onNodeWithText("Kumo · Tidewater", useUnmergedTree = true).performTouchInput { click(Offset(4f, centerY)) }
        assertEquals(listOf("Kumo"), artists)
        assertEquals(1, played)
    }

    @Test
    fun aSectionShowsAllWhenThereIsMore() {
        var opened = false
        rule.setContent {
            MaterialTheme { SectionHeader("Releases", 1234, { opened = true }) }
        }
        rule.onNodeWithText("1,234").assertExists()
        rule.onNodeWithText("Show all").performClick()
        assertEquals(true, opened)
    }
}
