package io.github.defvs.sazanami.platform

import android.app.Notification
import android.app.Service
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.time.Duration.Companion.minutes
import kotlin.time.Duration.Companion.seconds

/**
 * What keeps the process alive for downloads when the app is out of sight: a user-initiated data transfer job on
 * Android 14 and later, a dataSync foreground service below. Started while the app is visible (the system refuses
 * both from the background), as soon as a download runs; each ends when no download runs any more.
 */
object DownloadCarrier {
    private const val TAG = "szn-dl"

    /** The job's id (JobScheduler ids are per app). */
    const val JOB_ID = 1

    /** Makes sure the carrier runs (call while the app is visible, with a download running). */
    fun ensure(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            schedule(context)
        } else if (!DownloadService.running) {
            try {
                ContextCompat.startForegroundService(context, Intent(context, DownloadService::class.java))
            } catch (e: IllegalStateException) {
                Log.w(TAG, "downloads service: ${e.message}")
            }
        }
    }

    /** Stops the carrier (Quit). */
    fun stop(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            context.getSystemService(JobScheduler::class.java).cancel(JOB_ID)
        }
        context.stopService(Intent(context, DownloadService::class.java))
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun schedule(context: Context) {
        val js = context.getSystemService(JobScheduler::class.java)
        if (js.getPendingJob(JOB_ID) != null || DownloadJobService.running) return
        val left = Platform.of(context).transfers.state.value.busyDownloads.sumOf { (it.bytesTotal - it.bytesDone).coerceAtLeast(0) }
        val job = JobInfo.Builder(JOB_ID, ComponentName(context, DownloadJobService::class.java))
            .setUserInitiated(true)
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setEstimatedNetworkBytes(left.coerceAtLeast(1L), JobInfo.NETWORK_BYTES_UNKNOWN.toLong())
            .setPersisted(true)
            .build()
        val r = js.schedule(job)
        Log.i(TAG, "downloads job: ${if (r == JobScheduler.RESULT_SUCCESS) "scheduled" else "refused"}")
    }

    /**
     * Runs while a download runs: holds the node and shows [Platform.downloadsSummary]. Returns when none runs (true)
     * or when [stopped] is set by the system (false).
     */
    internal suspend fun carry(platform: Platform, show: (Notification) -> Unit): Boolean {
        platform.keeper.hold(Hold.DOWNLOADS_JOB)
        try {
            // Show something at once (the job and the service must); the watcher's summary replaces it.
            var shown: Notification = platform.downloadsSummary.value ?: platform.notifications.downloadsSummary("")
            show(shown)
            // The node may take a while to start (a job after a reboot).
            withTimeoutOrNull(2.minutes) { platform.node.state.first { it is NodeState.Running } } ?: return true
            var quietSince = 0L
            while (true) {
                platform.downloadsSummary.value?.takeIf { it !== shown }?.let {
                    shown = it
                    show(it)
                }
                val now = System.currentTimeMillis()
                if (platform.transfers.state.value.busyDownloads.isEmpty()) {
                    // A short grace: a paused job resumed, the next of a queue, the first poll after a start.
                    if (quietSince == 0L) quietSince = now
                    if (now - quietSince > GRACE.inWholeMilliseconds) return true
                } else {
                    quietSince = 0
                }
                delay(1.seconds)
            }
        } finally {
            platform.keeper.release(Hold.DOWNLOADS_JOB)
        }
    }

    private val GRACE = 10.seconds
}

/** The downloads job (Android 14 and later): a user-initiated data transfer job, one for all downloads. */
@RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
class DownloadJobService : JobService() {
    private var work: Job? = null

    override fun onStartJob(params: JobParameters): Boolean {
        running = true
        val platform = Platform.of(this)
        Log.i(TAG, "downloads job started")
        work = platform.scope.launch {
            val done = DownloadCarrier.carry(platform) { n ->
                setNotification(params, Notifications.ID_DOWNLOADS, n, JOB_END_NOTIFICATION_POLICY_REMOVE)
            }
            running = false
            Log.i(TAG, "downloads job finished")
            if (done) jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        Log.i(TAG, "downloads job stopped by the system: reason ${params.stopReason}")
        work?.cancel()
        running = false
        // Again when the system allows (the network back, the pressure gone), while downloads remain.
        return Platform.of(this).transfers.state.value.busyDownloads.isNotEmpty()
    }

    // The node hears of network changes from NetworkMonitor; without this override, the system logs a warning each
    // time it would have told the job.
    override fun onNetworkChanged(params: JobParameters) = Unit

    companion object {
        private const val TAG = "szn-dl"

        /** Whether the job runs now. */
        @Volatile
        var running = false
            private set
    }
}

/** The downloads service (Android 13 and below): a dataSync foreground service, while downloads run. */
class DownloadService : Service() {
    private var work: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val platform = Platform.of(this)
        if (!running) {
            running = true
            startInForeground(platform.downloadsSummary.value ?: platform.notifications.downloadsSummary(""))
            work = platform.scope.launch {
                DownloadCarrier.carry(platform) { n -> platform.notifications.post(Notifications.ID_DOWNLOADS, n) }
                stopSelf()
            }
        }
        return START_NOT_STICKY
    }

    private fun startInForeground(n: Notification) {
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0
        ServiceCompat.startForeground(this, Notifications.ID_DOWNLOADS, n, type)
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        // dataSync's daily limit (Android 15, never reached here: this service runs on 13 and below only).
        stopSelf()
    }

    override fun onDestroy() {
        work?.cancel()
        running = false
        super.onDestroy()
    }

    companion object {
        /** Whether the service runs now. */
        @Volatile
        var running = false
            private set
    }
}
