package io.github.defvs.sazanami.platform

import android.app.Application
import android.app.Notification
import android.app.PendingIntent
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertTrue
import org.junit.Ignore
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** Bug hunt (apps, part plat): download notifications' taps and buttons. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [36])
class HuntPlatNotificationsTest {
    private val context: Application = ApplicationProvider.getApplicationContext()
    private val n = Notifications(context)

    private fun what(p: PendingIntent): String {
        val i = shadowOf(p).savedIntent
        return listOf(Notifications.EXTRA_OPEN, Notifications.EXTRA_JOB, Notifications.EXTRA_CANCEL)
            .joinToString(" ") { "${it.substringAfterLast('.')}=${i.getStringExtra(it)}" }
    }

    /**
     * APPS-8: the node numbers its downloads 1, 2, 3…, so their ids' hash codes follow each other, and the request
     * codes of one download's PendingIntents (hash, +1, +2, +3) are those of the next ones'. Same request code, same
     * intent (MainActivity; extras do not count), FLAG_UPDATE_CURRENT: the notifications share one PendingIntent and
     * the last one built sets what it does for all of them.
     */
    @Ignore("hunt: APPS-8")
    @Test
    fun eachDownloadKeepsItsOwnTapsAndButtons() {
        val wrong = mutableListOf<String>()
        // Download 1 ended while 2 runs; the watcher rebuilds 2's notification at its next poll.
        val ended1 = n.downloadEnded("1", "Tidewater", "Done · 196 MB")
        val before = what(ended1.contentIntent)
        n.download("2", "Platform 4", "10.0 %", 10, paused = false, resumeInPlace = false)
        val after = what(ended1.contentIntent)
        if (after != before) wrong += "tapping 1's Done: was [$before], now [$after]"

        // Downloads 1 and 3 running: 3's notification is built after 1's at each poll.
        val running1 = n.download("1", "Tidewater", "42.0 %", 42, paused = false, resumeInPlace = false)
        val cancel1 = running1.actions.single { it.title.toString() == "Cancel" }.actionIntent
        val cancelBefore = what(cancel1)
        val running3: Notification = n.download("3", "Low Tide", "5.0 %", 5, paused = false, resumeInPlace = false)
        val cancelAfter = what(cancel1)
        if (cancelAfter != cancelBefore) wrong += "1's Cancel: was [$cancelBefore], now [$cancelAfter]"
        val tap3 = what(running3.contentIntent)
        if (!tap3.contains("JOB=3")) wrong += "tapping 3 gives [$tap3]"

        assertTrue(wrong.joinToString("\n"), wrong.isEmpty())
    }
}
