package io.github.defvs.sazanami.backup

import android.app.Application
import androidx.activity.ComponentActivity
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isEnabled
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.core.app.ApplicationProvider
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.ffi.BackupContents
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.ffi.SznException
import io.github.defvs.sazanami.platform.FakeSznNode
import io.github.defvs.sazanami.theme.ThemeMode
import io.github.defvs.sazanami.theme.ThemePrefs
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** A restore from Settings, against a fake node. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class RestoreFlowTest {
    @get:Rule
    val rule = createAndroidComposeRule<ComponentActivity>()

    private val context: Application = ApplicationProvider.getApplicationContext()
    private val systemName = systemNameOf

    // The node names the system; no native library here.
    @Before
    fun names() {
        systemNameOf = { it }
    }

    @After
    fun namesBack() {
        systemNameOf = systemName
    }

    /**
     * APPS-25. Back stays enabled while the restore runs: it drops the restore under way, a call that waits on the
     * native side for the restore to end, on the main thread (an ANR with a large backup).
     */
    @Test
    fun backWhileTheRestoreRunsWaitsForIt() {
        // A file Android's backup brought back on a phone with no node yet: the one a restore can take without a picker.
        File(context.filesDir, Backups.SYSTEM_FILE).apply { parentFile?.mkdirs() }.writeText("backup")
        val node = FakeSznNode(NodeState.NoNode)
        node.holdsRoot = true
        node.contents = BackupContents(1_700_000_000u, "Sazanami 0.4.0", "android", 3u, 0u, 0u, 0u, 1u, 0u, 12u, false)
        val release = CountDownLatch(1)
        node.onRestore = {
            release.await(20, TimeUnit.SECONDS)
            """{"made":1700000000}"""
        }
        val backups = Backups(context, NodeController(node, Dispatchers.IO), ThemePrefs(context))
        node.become(NodeState.Running("127.0.0.1:1"))
        runBlocking {
            assertTrue(backups.loadBroughtBack().isSuccess)
            assertTrue(backups.openHeld().isSuccess)
        }
        var left = 0
        rule.setContent {
            MaterialTheme { RestoreFlow(backups, firstStart = false, uri = null, onLeave = { left++ }, onDone = {}) }
        }
        rule.onNodeWithText("Continue").performClick()
        rule.onNodeWithText("Restore").performClick()
        rule.waitUntil(10_000) { "restore" in node.calls }
        rule.runOnUiThread { rule.activity.onBackPressedDispatcher.onBackPressed() }
        rule.waitForIdle()
        release.countDown()
        rule.waitUntil(10_000) { "restored" in node.calls }
        rule.waitForIdle()
        assertEquals("Back dropped the restore while it ran", listOf("load", "open", "restore", "restored"), node.calls.toList().take(4))
        assertEquals("Back left the restore under way", 0, left)
    }

    /**
     * APPS-25, across a rotation: the page is made again while the restore runs. Back must not drop the restore under
     * way then, and must leave again once the restore ended (here it fails: the file stays open, Restore comes back).
     */
    @Test
    fun backAfterARotationWhileTheRestoreRunsWaitsForIt() {
        File(context.filesDir, Backups.SYSTEM_FILE).apply { parentFile?.mkdirs() }.writeText("backup")
        val node = FakeSznNode(NodeState.NoNode)
        node.holdsRoot = true
        node.contents = BackupContents(1_700_000_000u, "Sazanami 0.4.0", "android", 3u, 0u, 0u, 0u, 1u, 0u, 12u, false)
        val release = CountDownLatch(1)
        node.onRestore = {
            release.await(20, TimeUnit.SECONDS)
            throw SznException.Failed("no space left")
        }
        val backups = Backups(context, NodeController(node, Dispatchers.IO), ThemePrefs(context))
        node.become(NodeState.Running("127.0.0.1:1"))
        runBlocking {
            assertTrue(backups.loadBroughtBack().isSuccess)
            assertTrue(backups.openHeld().isSuccess)
        }
        var left = 0
        val tester = StateRestorationTester(rule)
        tester.setContent {
            MaterialTheme { RestoreFlow(backups, firstStart = false, uri = null, onLeave = { left++ }, onDone = {}) }
        }
        try {
            rule.onNodeWithText("Continue").performClick()
            rule.onNodeWithText("Restore").performClick()
            rule.waitUntil(10_000) { "restore" in node.calls }
            tester.emulateSavedInstanceStateRestore()
            rule.runOnUiThread { rule.activity.onBackPressedDispatcher.onBackPressed() }
            rule.waitForIdle()
            assertEquals("Back after a rotation dropped the restore while it ran", listOf("load", "open", "restore"), node.calls.toList())
            assertEquals("Back after a rotation left the restore under way", 0, left)
        } finally {
            release.countDown()
        }
        // The restore's end reaches the page made again: Restore can be pressed again.
        rule.waitUntil(10_000) { rule.onAllNodes(hasText("Restore") and isEnabled()).fetchSemanticsNodes().isNotEmpty() }
        rule.runOnUiThread { rule.activity.onBackPressedDispatcher.onBackPressed() }
        rule.waitForIdle()
        assertEquals("Back after the restore ended did not drop the file", "forget", node.calls.last())
        assertEquals("Back after the restore ended did not leave", 1, left)
    }

    /**
     * A rotation while the restore runs does not lose the restore's end with the page: the report shows, the app's
     * preferences and the folders to pick again are kept, and Restore is not offered again.
     */
    @Test
    fun aRotationWhileTheRestoreRunsKeepsItsEnd() {
        File(context.filesDir, Backups.SYSTEM_FILE).apply { parentFile?.mkdirs() }.writeText("backup")
        val node = FakeSznNode(NodeState.NoNode)
        node.holdsRoot = true
        node.contents = BackupContents(1_700_000_000u, "Sazanami 0.4.0", "android", 3u, 0u, 0u, 1u, 0u, 2u, 12u, false)
        val release = CountDownLatch(1)
        node.onRestore = {
            release.await(20, TimeUnit.SECONDS)
            """
            {"made":1700000000,"prefs":{"android":{"theme":"dark"}},
             "folders":[{"path":"/storage/emulated/0/Music","shared":true,"groups":[],"state":"missing"}]}
            """.trimIndent()
        }
        val theme = ThemePrefs(context)
        val backups = Backups(context, NodeController(node, Dispatchers.IO), theme)
        node.become(NodeState.Running("127.0.0.1:1"))
        runBlocking {
            assertTrue(backups.loadBroughtBack().isSuccess)
            assertTrue(backups.openHeld().isSuccess)
        }
        val tester = StateRestorationTester(rule)
        tester.setContent {
            MaterialTheme { RestoreFlow(backups, firstStart = false, uri = null, onLeave = {}, onDone = {}) }
        }
        try {
            rule.onNodeWithText("Continue").performClick()
            // Below the fold on a small screen: a click there would not land.
            rule.onNodeWithText("2 settings").performScrollTo().performClick().assertIsOn()
            rule.onNodeWithText("Restore").performClick()
            rule.waitUntil(10_000) { "restore" in node.calls }
            tester.emulateSavedInstanceStateRestore()
        } finally {
            release.countDown()
        }
        rule.waitUntil(10_000) { "restored" in node.calls }
        // The page settles: the report, or Restore offered again.
        rule.waitUntil(10_000) {
            rule.onAllNodes(hasText("Done") or (hasText("Restore") and isEnabled())).fetchSemanticsNodes().isNotEmpty()
        }
        rule.waitForIdle()
        assertEquals("The app's preferences were not put back", ThemeMode.Dark, theme.choice.value.mode)
        assertEquals(
            "The folders to pick again were lost",
            listOf("/storage/emulated/0/Music"),
            backups.lastRestore.value?.toPick?.map { it.path },
        )
        assertTrue("The report does not show", rule.onAllNodesWithText("Done").fetchSemanticsNodes().isNotEmpty())
        assertTrue("Restore is offered again", rule.onAllNodesWithText("Restore").fetchSemanticsNodes().isEmpty())
    }
}
