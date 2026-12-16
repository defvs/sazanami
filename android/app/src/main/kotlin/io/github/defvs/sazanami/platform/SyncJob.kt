package io.github.defvs.sazanami.platform

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.os.PersistableBundle
import android.util.Log
import androidx.core.content.edit
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonObject
import kotlin.time.Duration.Companion.hours
import kotlin.time.Duration.Companion.minutes
import kotlin.time.Duration.Companion.seconds

/**
 * The periodic sync while background sharing is off: every 4 hours (as the system allows: later in Doze and in the
 * rarer standby buckets), on Wi-Fi only when the node shares on Wi-Fi only, the node starts, syncs the feeds it
 * follows and its groups (`POST /api/sync`), announces, and stops. With background sharing on the node syncs by
 * itself and the job finds it running: it only asks for a round.
 */
class SyncJobService : JobService() {
    private var work: Job? = null

    override fun onStartJob(params: JobParameters): Boolean {
        val platform = Platform.of(this)
        work = platform.scope.launch {
            platform.keeper.hold(Hold.SYNC)
            try {
                val ok = round(platform)
                Log.i(TAG, "sync job: ${if (ok) "done" else "the node did not answer"}")
            } finally {
                platform.keeper.release(Hold.SYNC)
            }
            jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        Log.i(TAG, "sync job stopped by the system")
        work?.cancel()
        Platform.of(this).keeper.release(Hold.SYNC)
        return false
    }

    /** One round: waits for the node, asks for a sync, waits until it ends (at most [ROUND]). */
    private suspend fun round(platform: Platform): Boolean {
        withTimeoutOrNull(2.minutes) { platform.node.state.first { it is NodeState.Running } } ?: return false
        // Let the node meet some peers first (bootstrap, the DHT).
        delay(WARMUP)
        val r = platform.node.api.post<JsonObject>("/api/sync")
        if (r is ApiResult.Failure) {
            Log.w(TAG, "sync: ${r.message}")
            return false
        }
        withTimeoutOrNull(ROUND) {
            while (true) {
                delay(5.seconds)
                val s = (platform.node.api.get<JsonObject>("/api/status") as? ApiResult.Ok)?.value
                val syncing = (s?.get("net") as? JsonObject)?.get("syncing")?.toString() == "true"
                if (!syncing) break
            }
        }
        lastRun(platform.context, System.currentTimeMillis())
        return true
    }

    companion object {
        private const val TAG = "szn-sync"
        const val JOB_ID = 2
        val PERIOD = 4.hours
        private val WARMUP = 20.seconds
        private val ROUND = 8.minutes

        /** The job's extra that says which network it was scheduled for. */
        private const val WIFI_ONLY = "wifi_only"

        /** Schedules the job (again when [wifiOnly] changed); kept across reboots. */
        fun schedule(context: Context, wifiOnly: Boolean) {
            val js = context.getSystemService(JobScheduler::class.java)
            val net = if (wifiOnly) JobInfo.NETWORK_TYPE_UNMETERED else JobInfo.NETWORK_TYPE_ANY
            val pending = js.getPendingJob(JOB_ID)
            if (pending != null && pending.extras.getBoolean(WIFI_ONLY, !wifiOnly) == wifiOnly) return
            val job = JobInfo.Builder(JOB_ID, ComponentName(context, SyncJobService::class.java))
                .setExtras(PersistableBundle().apply { putBoolean(WIFI_ONLY, wifiOnly) })
                .setPeriodic(PERIOD.inWholeMilliseconds, 1.hours.inWholeMilliseconds)
                .setRequiredNetworkType(net)
                .setRequiresBatteryNotLow(true)
                .setPersisted(true)
                .build()
            js.schedule(job)
            Log.i(TAG, "sync job every ${PERIOD.inWholeHours} h${if (wifiOnly) ", on Wi-Fi" else ""}")
        }

        fun cancel(context: Context) = context.getSystemService(JobScheduler::class.java).cancel(JOB_ID)

        private fun lastRun(context: Context, ms: Long) =
            context.getSharedPreferences("platform", Context.MODE_PRIVATE).edit { putLong("last_sync_job_ms", ms) }

        /** When the job last ran a round (ms since the epoch), or 0. */
        fun lastRun(context: Context): Long =
            context.getSharedPreferences("platform", Context.MODE_PRIVATE).getLong("last_sync_job_ms", 0)
    }
}
