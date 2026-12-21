package io.github.defvs.sazanami.platform

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.nav.NavRequests
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.time.Duration

/** The download notifications the watcher keeps, against a fake node. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class TransferWatcherTest {
    private val context: Application = ApplicationProvider.getApplicationContext()
    private val nm = context.getSystemService(NotificationManager::class.java)

    @Before
    fun allow() = shadowOf(context).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)

    private fun settle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))

    private fun shown(job: String): Notification? = nm.activeNotifications.firstOrNull { it.id == Notifications.idOf(job) }?.notification

    private fun ongoing(n: Notification?): Boolean = n != null && (n.flags and Notification.FLAG_ONGOING_EVENT) != 0

    private fun node(downloads: String): FakeSznNode = FakeSznNode().apply {
        answer = { _, path, _ -> 200 to if (path == "/api/downloads") downloads else "{}" }
    }

    private val running1 =
        """{"downloads":[{"id":1,"title":"Tidewater","state":"running","bytes_done":10,"bytes_total":100,"down_rate":1000}]}"""

    /**
     * APPS-17: the node stops under a running download (a failure, or the process going): its notification kept
     * "running" with Pause, ongoing, though nothing moves and Pause cannot work.
     */
    @Test
    fun aRunningDownloadShowsPausedOnceTheNodeStops() {
        val node = node(running1)
        val platform = Platform(context, NodeController(node, Dispatchers.Unconfined), NavRequests())
        platform.transfers.install()
        settle()
        node.become(NodeState.Running("127.0.0.1:1"))
        settle()
        assertTrue("the running download shows", ongoing(shown("1")))
        node.become(NodeState.Failed("boom"))
        settle()
        val n = shown("1")
        assertNotNull("the download keeps its notification", n)
        assertFalse("the download still shows running", ongoing(n))
        assertEquals(listOf("Resume", "Cancel"), n!!.actions.map { it.title.toString() })
    }

    /**
     * A poll whose read of the downloads fails (a busy node) lists none: the running download's notification and the
     * summary over the downloads were taken down, and came back at the next poll that worked.
     */
    @Test
    fun aFailedPollKeepsTheDownloadNotifications() {
        var fail = false
        val node = FakeSznNode().apply {
            answer = { _, path, _ ->
                when {
                    path != "/api/downloads" -> 200 to "{}"
                    fail -> 503 to """{"error":"busy"}"""
                    else -> 200 to running1
                }
            }
        }
        val platform = Platform(context, NodeController(node, Dispatchers.Unconfined), NavRequests())
        platform.transfers.install()
        settle()
        node.become(NodeState.Running("127.0.0.1:1"))
        settle()
        assertTrue("the running download shows", ongoing(shown("1")))
        assertTrue("the summary shows", nm.activeNotifications.any { it.id == Notifications.ID_DOWNLOADS })
        fail = true
        platform.transfers.pollSoon()
        settle()
        assertTrue("a failed poll took down the running download's notification", ongoing(shown("1")))
        assertTrue("a failed poll took down the summary", nm.activeNotifications.any { it.id == Notifications.ID_DOWNLOADS })
    }

    /** APPS-17: a download notification an earlier process left (killed under a download) is taken down at the first poll. */
    @Test
    fun aDownloadNotificationLeftByAnEarlierProcessGoes() {
        val old = Notifications(context).download("7", "Low Tide", "42.0 %", 42, paused = false, resumeInPlace = false)
        nm.notify(Notifications.idOf("7"), old)
        val done = Notifications(context).downloadEnded("6", "Platform 4", "Done · 196 MB")
        nm.notify(Notifications.idOf("6", ended = true), done)
        val node = node(running1)
        val platform = Platform(context, NodeController(node, Dispatchers.Unconfined), NavRequests())
        platform.transfers.install()
        settle()
        node.become(NodeState.Running("127.0.0.1:1"))
        settle()
        assertNotNull(shown("1"))
        assertNull("an earlier process's download notification stays", shown("7"))
        assertTrue("a finished download's notification is kept", nm.activeNotifications.any { it.id == Notifications.idOf("6", ended = true) })
    }
}
