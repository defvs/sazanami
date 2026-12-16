package io.github.defvs.sazanami.platform

import android.Manifest
import android.app.NotificationManager
import android.app.job.JobInfo
import android.app.job.JobScheduler
import android.os.Build
import android.os.ParcelFileDescriptor
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.isSetUp
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.core.MainActivity
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import kotlin.time.Duration.Companion.seconds

/** On a device: the node's holds, background sharing and Quit, Restart, the sync job, the Permissions step. */
@RunWith(AndroidJUnit4::class)
class PlatformTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val services = AppServices.of(context)
    private val platform = services.platform

    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    @Before
    fun setUp() = runBlocking {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InstrumentationRegistry.getInstrumentation().uiAutomation
                .grantRuntimePermission(context.packageName, Manifest.permission.POST_NOTIFICATIONS)
        }
        if (!services.node.state.value.isSetUp) {
            val key = File(context.cacheDir, "plat-root.key").apply { delete() }
            val fd = ParcelFileDescriptor.open(key, ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_WRITE_ONLY)
            val created = services.node.createIdentity(fd, passphrase = null, label = "Platform test")
            check(created.isSuccess) { "createIdentity: ${created.exceptionOrNull()}" }
            key.delete()
        }
        services.node.start()
        assertTrue(services.node.awaitStarted(90.seconds) is NodeState.Running)
    }

    @Test
    fun backgroundSharingShowsTheNodeAndQuitStopsEverything() = runBlocking {
        withContext(Dispatchers.Main) { platform.setKeepSharing(true) }
        withTimeout(20.seconds) { platform.sharing.first { it } }
        assertTrue(platform.keeper.holds(Hold.SHARING))
        val nm = context.getSystemService(NotificationManager::class.java)
        val node = withTimeout(20.seconds) {
            while (nm.activeNotifications.none { it.id == Notifications.ID_NODE }) delay(200)
            nm.activeNotifications.first { it.id == Notifications.ID_NODE }
        }
        assertEquals(Notifications.CH_NODE, node.notification.channelId)
        assertEquals("Quit", node.notification.actions.single().title.toString())

        // Quit, as the notification's button does.
        node.notification.actions.single().actionIntent.send()
        withTimeout(30.seconds) { platform.sharing.first { !it } }
        withTimeout(30.seconds) { services.node.state.first { it is NodeState.Stopped } }
        assertFalse(NodeService.running)
        assertTrue(nm.activeNotifications.none { it.id == Notifications.ID_NODE })
        // A setting, not a session: sharing starts again with the app.
        assertTrue(platform.prefs.keepSharing.value)
        withContext(Dispatchers.Main) { platform.setKeepSharing(false) }
    }

    @Test
    fun restartAppliesARestartSetting() = runBlocking {
        val api = services.node.api
        val before = (api.get<SettingsAnswer>("/api/settings") as ApiResult.Ok).value
        val mdns = (before.settings["mdns"] as JsonPrimitive).content.toBoolean()
        val changed = api.post<SettingsAnswer, Map<String, Boolean>>("/api/settings", mapOf("mdns" to !mdns))
        assertTrue("$changed", changed is ApiResult.Ok && "mdns" in changed.value.pending)
        assertTrue(platform.restart().isSuccess)
        assertTrue(services.node.awaitStarted(90.seconds) is NodeState.Running)
        val after = (api.get<SettingsAnswer>("/api/settings") as ApiResult.Ok).value
        assertFalse("mdns" in after.pending)
        // Back as it was.
        api.post<SettingsAnswer, Map<String, Boolean>>("/api/settings", mapOf("mdns" to mdns))
        platform.restart()
        Unit
    }

    @Test
    fun theSyncJobIsScheduled() {
        val job = context.getSystemService(JobScheduler::class.java).getPendingJob(SyncJobService.JOB_ID)
        assertNotNull(job)
        assertTrue(job!!.isPeriodic)
        assertTrue(job.isPersisted)
        val net = if (platform.prefs.wifiOnly) JobInfo.NETWORK_TYPE_UNMETERED else JobInfo.NETWORK_TYPE_ANY
        // `requiredNetwork` replaces it from Android 9 on; the app starts on 8.0.
        @Suppress("DEPRECATION")
        assertEquals(net, job.networkType)
    }

    @Test
    fun theNetworkIsReported() = runBlocking {
        val v = withTimeout(30.seconds) { platform.network.view.first { it?.reported == true } }!!
        assertEquals("phone", v.profile)
        assertTrue(v.kind in setOf("wifi", "ethernet", "cellular", "vpn", "other"))
        val status = (services.node.api.get<JsonObject>("/api/network") as ApiResult.Ok).value
        assertEquals(JsonPrimitive(true), status["reported"])
    }

    @Test
    fun permissionsStepShowsOnceAndContinues() {
        platform.prefs.permissionsStepDone = false
        compose.activityRule.scenario.recreate()
        compose.waitUntil(20_000) { compose.onAllNodesWithTextExists("Permissions") }
        compose.onNodeWithText("Keep sharing in the background").assertExists()
        compose.onNodeWithText("Battery optimization").assertExists()
        compose.onNodeWithText("Continue").performClick()
        compose.waitUntil(10_000) { !compose.onAllNodesWithTextExists("Permissions") }
        assertTrue(platform.prefs.permissionsStepDone)
    }
}

private fun androidx.compose.ui.test.junit4.AndroidComposeTestRule<*, *>.onAllNodesWithTextExists(text: String): Boolean =
    onAllNodes(androidx.compose.ui.test.hasText(text)).fetchSemanticsNodes().isNotEmpty()
