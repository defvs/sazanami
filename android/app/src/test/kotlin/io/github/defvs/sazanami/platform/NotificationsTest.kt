package io.github.defvs.sazanami.platform

import android.Manifest
import android.app.Application
import android.app.NotificationManager
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class NotificationsTest {
    private val context: Application = ApplicationProvider.getApplicationContext()
    private val n = Notifications(context)

    @Test
    fun channels() {
        n.install()
        val nm = context.getSystemService(NotificationManager::class.java)
        val ids = nm.notificationChannels.map { it.id }.toSet()
        assertEquals(setOf(Notifications.CH_NODE, Notifications.CH_DOWNLOADS, Notifications.CH_DONE), ids)
        assertEquals(NotificationManager.IMPORTANCE_LOW, nm.getNotificationChannel(Notifications.CH_NODE).importance)
        assertEquals(NotificationManager.IMPORTANCE_DEFAULT, nm.getNotificationChannel(Notifications.CH_DONE).importance)
    }

    @Test
    fun nodeNotificationHasQuit() {
        val node = n.node("Node running", "4 peers · ↓ 1.23 MB/s · ↑ 310 kB/s")
        assertEquals(listOf("Quit"), node.actions.map { it.title.toString() })
        assertTrue(node.flags and android.app.Notification.FLAG_ONGOING_EVENT != 0)
    }

    @Test
    fun downloadActions() {
        val running = n.download("7", "Tidewater", "42.0 %", 42, paused = false, resumeInPlace = false)
        assertEquals(listOf("Pause", "Cancel"), running.actions.map { it.title.toString() })
        assertEquals(Notifications.GROUP_DOWNLOADS, running.group)
        val paused = n.download("7", "Tidewater", "Paused · 42.0 %", 42, paused = true, resumeInPlace = false)
        assertEquals(listOf("Resume", "Cancel"), paused.actions.map { it.title.toString() })
        // Resume opens the app when the node does not run in the background; Cancel always asks in the app.
        assertTrue(shadowOf(paused.actions[0].actionIntent).isActivity)
        assertTrue(shadowOf(paused.actions[1].actionIntent).isActivity)
        val inPlace = n.download("7", "Tidewater", "Paused · 42.0 %", 42, paused = true, resumeInPlace = true)
        assertTrue(shadowOf(inPlace.actions[0].actionIntent).isBroadcast)
    }

    @Test
    fun idsKeepRunningAndEndedApart() {
        assertNotEquals(Notifications.idOf("7"), Notifications.idOf("7", ended = true))
        assertNotEquals(Notifications.idOf("7"), Notifications.idOf("8"))
        assertTrue(Notifications.idOf("7") > Notifications.ID_DOWNLOADS)
    }

    @Test
    fun repeatsAreNotPostedAndPostsAreSpaced() {
        shadowOf(context).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        n.install()
        val nm = shadowOf(context.getSystemService(NotificationManager::class.java))
        val first = n.download("7", "Tidewater", "42.0 %", 42, paused = false, resumeInPlace = false)
        n.post(Notifications.idOf("7"), first)
        assertSame(first, nm.getNotification(Notifications.idOf("7")))
        // The same again: not posted (the first stays).
        n.post(Notifications.idOf("7"), n.download("7", "Tidewater", "42.0 %", 42, paused = false, resumeInPlace = false))
        // Another one at once waits its turn; the latest for an id replaces the one waiting.
        n.post(Notifications.idOf("8"), n.download("8", "Platform 4", "10.0 %", 10, paused = false, resumeInPlace = false))
        val latest = n.download("8", "Platform 4", "11.0 %", 11, paused = false, resumeInPlace = false)
        n.post(Notifications.idOf("8"), latest)
        assertSame(first, nm.getNotification(Notifications.idOf("7")))
        assertNull(nm.getNotification(Notifications.idOf("8")))
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        assertSame(latest, nm.getNotification(Notifications.idOf("8")))
        // Changed: posted again.
        val moved = n.download("7", "Tidewater", "43.0 %", 43, paused = false, resumeInPlace = false)
        n.post(Notifications.idOf("7"), moved)
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        assertSame(moved, nm.getNotification(Notifications.idOf("7")))
    }
}
