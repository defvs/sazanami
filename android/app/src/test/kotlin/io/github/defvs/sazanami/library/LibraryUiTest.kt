package io.github.defvs.sazanami.library

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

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
