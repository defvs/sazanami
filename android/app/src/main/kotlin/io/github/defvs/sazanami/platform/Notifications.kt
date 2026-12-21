package io.github.defvs.sazanami.platform

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.core.MainActivity

/**
 * The app's notification channels and the notifications the platform posts: the node's (background sharing), one
 * per running download in one group, and one per finished download.
 *
 * Channels: `node` (low: silent, no badge), `downloads` (low), `downloads_done` (default: it may sound once).
 */
class Notifications(private val context: Context) {
    private val manager = NotificationManagerCompat.from(context)

    fun install() {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(CH_NODE, context.getString(R.string.plat_channel_node), NotificationManager.IMPORTANCE_LOW)
                    .apply {
                        description = context.getString(R.string.plat_channel_node_text)
                        setShowBadge(false)
                    },
                NotificationChannel(CH_DOWNLOADS, context.getString(R.string.plat_channel_downloads), NotificationManager.IMPORTANCE_LOW)
                    .apply {
                        description = context.getString(R.string.plat_channel_downloads_text)
                        setShowBadge(false)
                    },
                NotificationChannel(CH_DONE, context.getString(R.string.plat_channel_done), NotificationManager.IMPORTANCE_DEFAULT)
                    .apply { description = context.getString(R.string.plat_channel_done_text) },
            ),
        )
    }

    /** Whether notifications show at all (the permission on Android 13 and later, and the app's switch). */
    fun allowed(): Boolean = manager.areNotificationsEnabled() &&
        (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED)

    // What each id shows, and what waits to be shown: Android drops updates past about 5 a second for an app (and
    // collapses a notification the user opened at each update), so an unchanged one is not posted again and posts are
    // spaced by POST_GAP_MS, the latest for an id replacing the one waiting.
    private val lock = Any()
    private val shown = HashMap<Int, String>()
    private val waiting = LinkedHashMap<Int, Notification>()
    private val handler = Handler(Looper.getMainLooper())
    private var nextAt = 0L
    private var scheduled = false
    private val drain = Runnable {
        synchronized(lock) {
            scheduled = false
            drainLocked()
        }
    }

    /** Posts [n] as [id] when notifications are allowed; not again while it shows the same, at most a few a second. */
    fun post(id: Int, n: Notification) {
        if (!allowed()) return
        synchronized(lock) {
            if (shown[id] == signature(n) && showing(id)) {
                waiting.remove(id)
                return
            }
            waiting[id] = n
            if (!scheduled && SystemClock.uptimeMillis() >= nextAt) drainLocked() else scheduleLocked()
        }
    }

    fun cancel(id: Int) {
        synchronized(lock) {
            waiting.remove(id)
            shown.remove(id)
        }
        manager.cancel(id)
    }

    /**
     * Takes down the running and paused downloads' notifications that show, but [keep]: an earlier process's, killed
     * under a download (the summary is the downloads job's or service's own, and finished downloads' stay).
     */
    fun cancelDownloadsBut(keep: Set<Int>) {
        val shown = context.getSystemService(NotificationManager::class.java).activeNotifications
        for (s in shown) {
            if (s.id != ID_DOWNLOADS && s.id !in keep && s.notification.channelId == CH_DOWNLOADS) cancel(s.id)
        }
    }

    private fun drainLocked() {
        val first = waiting.entries.firstOrNull() ?: return
        waiting.remove(first.key)
        try {
            manager.notify(first.key, first.value)
            shown[first.key] = signature(first.value)
        } catch (_: SecurityException) {
            // Taken back between the check and the call.
        }
        nextAt = SystemClock.uptimeMillis() + POST_GAP_MS
        if (waiting.isNotEmpty()) scheduleLocked()
    }

    private fun scheduleLocked() {
        if (scheduled) return
        scheduled = true
        handler.postAtTime(drain, maxOf(nextAt, SystemClock.uptimeMillis()))
    }

    /** Whether [id] still shows (the system removes a job's or service's own when it ends, the user may swipe one). */
    private fun showing(id: Int): Boolean =
        context.getSystemService(NotificationManager::class.java).activeNotifications.any { it.id == id }

    /** What a notification shows and does, to tell an update from a repeat. */
    private fun signature(n: Notification): String {
        val e = n.extras
        return listOf(
            NotificationCompat.getChannelId(n),
            e.getCharSequence(Notification.EXTRA_TITLE),
            e.getCharSequence(Notification.EXTRA_TEXT),
            e.getInt(Notification.EXTRA_PROGRESS),
            e.getInt(Notification.EXTRA_PROGRESS_MAX),
            e.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE),
            n.flags,
            n.contentIntent?.hashCode(),
            n.actions?.joinToString { "${it.title}@${it.actionIntent?.hashCode()}" },
        ).joinToString("|")
    }

    /**
     * Opens the app; [extras] tell [Platform.handleIntent] where to go and what to do. [key] (a download's) sets the
     * intent apart from the other notifications' ones: the system tells PendingIntents apart by their intent without
     * its extras, and the request codes, made from job ids, may meet.
     */
    fun openApp(requestCode: Int = 0, key: Uri? = null, extras: Intent.() -> Unit = {}): PendingIntent = PendingIntent.getActivity(
        context,
        requestCode,
        Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            data = key
            extras()
        },
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    /** An action handled by [ActionReceiver] (on [job]: set apart from other jobs' as [openApp] does). */
    fun action(action: String, requestCode: Int, job: String? = null): PendingIntent = PendingIntent.getBroadcast(
        context,
        requestCode,
        Intent(context, ActionReceiver::class.java).setAction(action).apply {
            job?.let {
                data = keyOf(it, "action")
                putExtra(ActionReceiver.EXTRA_JOB, it)
            }
        },
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    /** The node's notification: its state on one line, Quit. */
    fun node(title: String, text: String): Notification =
        NotificationCompat.Builder(context, CH_NODE)
            .setSmallIcon(R.drawable.ic_stat_sazanami)
            .setContentTitle(title)
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setShowWhen(false)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openApp())
            .addAction(0, context.getString(R.string.plat_quit), action(ActionReceiver.QUIT, RC_QUIT))
            .build()

    /** The downloads group's summary (also the downloads job's or service's own notification). */
    fun downloadsSummary(text: String): Notification =
        NotificationCompat.Builder(context, CH_DOWNLOADS)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(context.getString(R.string.plat_downloads_title))
            .setContentText(text)
            .setGroup(GROUP_DOWNLOADS)
            .setGroupSummary(true)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setShowWhen(false)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openApp(RC_DOWNLOADS) { putExtra(EXTRA_OPEN, OPEN_DOWNLOADS) })
            .build()

    /**
     * A running or paused download: progress, Pause or Resume, Cancel. Resume works in place while the node runs in
     * the background ([resumeInPlace]: background sharing on); otherwise it opens the app, which starts the node and
     * the downloads job (the system refuses both from the background).
     */
    fun download(job: String, title: String, text: String, percent: Int?, paused: Boolean, resumeInPlace: Boolean): Notification {
        val rc = job.hashCode()
        val b = NotificationCompat.Builder(context, CH_DOWNLOADS)
            .setSmallIcon(if (paused) android.R.drawable.ic_media_pause else android.R.drawable.stat_sys_download)
            .setContentTitle(title)
            .setContentText(text)
            .setGroup(GROUP_DOWNLOADS)
            .setOngoing(!paused)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setShowWhen(false)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setProgress(100, percent ?: 0, percent == null && !paused)
            .setContentIntent(openApp(rc, keyOf(job, "open")) { putExtra(EXTRA_OPEN, OPEN_JOB); putExtra(EXTRA_JOB, job) })
        if (paused) {
            val resume = if (resumeInPlace) {
                action(ActionReceiver.RESUME, rc + 1, job)
            } else {
                openApp(rc + 1, keyOf(job, "resume")) {
                    putExtra(EXTRA_OPEN, OPEN_JOB)
                    putExtra(EXTRA_JOB, job)
                    putExtra(EXTRA_RESUME, true)
                }
            }
            b.addAction(0, context.getString(R.string.plat_resume), resume)
        } else {
            b.addAction(0, context.getString(R.string.plat_pause), action(ActionReceiver.PAUSE, rc + 1, job))
        }
        b.addAction(0, context.getString(R.string.plat_cancel), cancelAsk(job, title, rc + 2))
        return b.build()
    }

    /** A download that ended: done (with its size) or failed (with why). Tapping opens its details. */
    fun downloadEnded(job: String, title: String, text: String): Notification =
        NotificationCompat.Builder(context, CH_DONE)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle(title)
            .setContentText(text)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setContentIntent(openApp(job.hashCode() + 3, keyOf(job, "ended")) { putExtra(EXTRA_OPEN, OPEN_JOB); putExtra(EXTRA_JOB, job) })
            .build()

    /** Cancel from a notification: the app opens on Downloads and asks first (prototype `sys-dl-cancel`). */
    private fun cancelAsk(job: String, title: String, rc: Int): PendingIntent = openApp(rc, keyOf(job, "cancel")) {
        putExtra(EXTRA_OPEN, OPEN_DOWNLOADS)
        putExtra(EXTRA_CANCEL, job)
        putExtra(EXTRA_TITLE, title)
    }

    companion object {
        const val CH_NODE = "node"
        const val CH_DOWNLOADS = "downloads"
        const val CH_DONE = "downloads_done"
        const val GROUP_DOWNLOADS = "downloads"

        /** The node's notification (the background sharing service's). */
        const val ID_NODE = 1

        /** The downloads group's summary (the downloads job's or service's). */
        const val ID_DOWNLOADS = 2

        /** What sets a download's intent of [kind] apart (`sazanami-notif://job/<job>/<kind>`); nothing reads it. */
        fun keyOf(job: String, kind: String): Uri =
            Uri.Builder().scheme("sazanami-notif").authority("job").appendPath(job).appendPath(kind).build()

        /** A download's notification id: running and finished ones apart. */
        fun idOf(job: String, ended: Boolean = false): Int = 1000 + (job.hashCode() and 0xffffff) * 2 + if (ended) 1 else 0

        /** Intent extras [Platform.handleIntent] reads. */
        const val EXTRA_OPEN = "io.github.defvs.sazanami.platform.OPEN"
        const val EXTRA_JOB = "io.github.defvs.sazanami.platform.JOB"
        const val EXTRA_RESUME = "io.github.defvs.sazanami.platform.RESUME"
        const val EXTRA_CANCEL = "io.github.defvs.sazanami.platform.CANCEL"
        const val EXTRA_TITLE = "io.github.defvs.sazanami.platform.TITLE"
        const val OPEN_DOWNLOADS = "downloads"
        const val OPEN_JOB = "job"

        /** The gap between two posts (Android drops updates past 5 a second). */
        private const val POST_GAP_MS = 300L

        private const val RC_QUIT = 1
        private const val RC_DOWNLOADS = 2
    }
}
