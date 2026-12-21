package io.github.defvs.sazanami.platform

import android.content.Context
import android.os.PowerManager
import android.util.Log
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlin.time.Duration
import kotlin.time.Duration.Companion.hours
import kotlin.time.Duration.Companion.minutes
import kotlin.time.Duration.Companion.seconds

/** A download as `GET /api/downloads` gives it (the fields the platform uses). */
@Serializable
data class DownloadRow(
    val id: Long,
    val title: String = "",
    val state: String = "",
    @SerialName("bytes_done") val bytesDone: Long = 0,
    @SerialName("bytes_total") val bytesTotal: Long = 0,
    @SerialName("down_rate") val downRate: Long = 0,
    @SerialName("eta_secs") val etaSecs: Long? = null,
    val waiting: String? = null,
    val size: Long? = null,
    val error: String? = null,
) {
    /** Running or rebuilding: it needs the node. */
    val busy: Boolean get() = state == "running" || state == "rebuilding"

    /** Running, rebuilding or paused: it has a notification. */
    val active: Boolean get() = busy || state == "paused"
}

@Serializable
internal data class DownloadList(val downloads: List<DownloadRow> = emptyList())

@Serializable
internal data class UploadRow(@SerialName("up_rate") val upRate: Long = 0)

@Serializable
internal data class UploadList(val uploads: List<UploadRow> = emptyList())

@Serializable
internal data class PlatStatus(val net: PlatNet? = null)

@Serializable
internal data class PlatNet(
    val running: Boolean = false,
    val connected: Int = 0,
    @SerialName("downloads_running") val downloadsRunning: Int = 0,
    val network: NetworkView? = null,
)

/** What moves now: peers, rates, the network's answer, the downloads. */
data class Transfers(
    val running: Boolean = false,
    val peers: Int = 0,
    val downRate: Long = 0,
    val upRate: Long = 0,
    val network: NetworkView? = null,
    val downloads: List<DownloadRow> = emptyList(),
) {
    val busyDownloads: List<DownloadRow> get() = downloads.filter { it.busy }
}

/**
 * Watches the node while it runs: peers and rates for the node's notification, the downloads for theirs, and the
 * holds and background carriers downloads need (the downloads job or service). Polls the node's API every 2 s while
 * the screen is on or something moves, every 10 s otherwise. While bytes move with the app out of sight, keeps a
 * timed partial wake lock, within a daily budget (docs/android/platform.md, "Wake locks").
 */
class TransferWatcher(private val platform: Platform) {
    private val context: Context get() = platform.context
    private val mutable = MutableStateFlow(Transfers())

    /** The last poll's outcome (empty while the node is not running). */
    val state: StateFlow<Transfers> = mutable.asStateFlow()

    /** Jobs seen active in this process: only those get a "done" notification (not old ones at each start). */
    private val seenActive = mutableSetOf<Long>()
    private val posted = mutableSetOf<Long>()
    private val wake = WakeBudget(context)

    /** The download notifications an earlier process left were taken down (at the first list read). */
    private var swept = false

    fun install() {
        val running = platform.node.state.map { it is NodeState.Running }.distinctUntilChanged()
        platform.scope.launch {
            running.collectLatest { r ->
                if (!r) {
                    idle()
                    return@collectLatest
                }
                while (true) {
                    poll()
                    delay(interval())
                }
            }
        }
    }

    /** Polls now (after a notification action, when the app comes back). */
    fun pollSoon() {
        platform.scope.launch { if (platform.node.state.value is NodeState.Running) poll() }
    }

    private fun interval(): Duration {
        val s = mutable.value
        val moving = s.downRate > 0 || s.upRate > 0 || s.busyDownloads.isNotEmpty()
        val screenOn = context.getSystemService(PowerManager::class.java).isInteractive
        return if (platform.visible.value || (moving && screenOn)) 2.seconds else if (moving) 5.seconds else 10.seconds
    }

    private suspend fun poll() {
        val api = platform.node.api
        val status = (api.get<PlatStatus>("/api/status") as? ApiResult.Ok)?.value?.net
        val read = (api.get<DownloadList>("/api/downloads") as? ApiResult.Ok)?.value?.downloads
        val downloads = read ?: emptyList()
        val up = (api.get<UploadList>("/api/uploads") as? ApiResult.Ok)?.value?.uploads.orEmpty().sumOf { it.upRate }
        val t = Transfers(
            running = status?.running ?: false,
            peers = status?.connected ?: 0,
            downRate = downloads.filter { it.state == "running" }.sumOf { it.downRate },
            upRate = up,
            network = status?.network,
            downloads = downloads,
        )
        mutable.value = t
        apply(t, listed = read != null)
    }

    /** The node stopped: no rates, no holds; paused downloads keep their notification, running ones show paused. */
    private fun idle() {
        val last = mutable.value
        val now = Transfers(downloads = last.downloads.map { if (it.busy) it.copy(state = "paused", downRate = 0, waiting = null) else it })
        mutable.value = now
        platform.keeper.release(Hold.DOWNLOADS)
        wake.release()
        if (!platform.quitting) {
            val n = platform.notifications
            for (d in now.downloads.filter { it.active && it.id in posted }) {
                n.post(Notifications.idOf(d.id.toString()), n.download(d.id.toString(), d.title, downloadText(d), percentOf(d), paused = true, resumeInPlace = platform.sharing.value))
            }
        }
        platform.updateNodeNotification()
    }

    /** Removes every download notification (Quit). */
    fun clearNotifications() {
        val n = platform.notifications
        (posted + seenActive).forEach {
            n.cancel(Notifications.idOf(it.toString()))
        }
        posted.clear()
        n.cancel(Notifications.ID_DOWNLOADS)
        wake.release()
    }

    /** Shows [t]; [listed]: its downloads are the node's list (read), not an empty one for a failed read. */
    private fun apply(t: Transfers, listed: Boolean) {
        if (platform.quitting) return
        val n = platform.notifications
        val busy = t.busyDownloads
        if (busy.isNotEmpty()) platform.keeper.hold(Hold.DOWNLOADS) else platform.keeper.release(Hold.DOWNLOADS)
        if (busy.isNotEmpty() && platform.visible.value) DownloadCarrier.ensure(context)

        // One notification per active download, a summary over them (the downloads job's own).
        val active = t.downloads.filter { it.active }
        for (d in active) {
            seenActive += d.id
            posted += d.id
            n.post(Notifications.idOf(d.id.toString()), n.download(d.id.toString(), d.title, downloadText(d), percentOf(d), d.state == "paused", platform.sharing.value))
        }
        for (d in t.downloads.filter { !it.active && it.id in posted }) {
            posted -= d.id
            n.cancel(Notifications.idOf(d.id.toString()))
            if (d.id in seenActive && (d.state == "done" || d.state == "failed")) {
                n.post(Notifications.idOf(d.id.toString(), ended = true), n.downloadEnded(d.id.toString(), d.title, endedText(d)))
            }
        }
        // Jobs gone from the list (cleared). Not after a failed read, which lists none: the notifications stay as they
        // are until a read works.
        val ids = t.downloads.map { it.id }.toSet()
        if (listed) {
            posted.filter { it !in ids }.forEach {
                posted -= it
                n.cancel(Notifications.idOf(it.toString()))
            }
        }
        // An earlier process's (killed under a download): those of jobs no longer active.
        if (listed && !swept) {
            swept = true
            n.cancelDownloadsBut(posted.map { Notifications.idOf(it.toString()) }.toSet())
        }
        if (listed) {
            platform.downloadsSummary.value = if (active.isEmpty()) null else n.downloadsSummary(summaryText(t, active))
            platform.downloadsSummary.value?.let { n.post(Notifications.ID_DOWNLOADS, it) }
                ?: n.cancel(Notifications.ID_DOWNLOADS)
        }

        if ((t.downRate > 0 || t.upRate > 0) && !platform.visible.value) wake.hold() else wake.release()
        platform.updateNodeNotification()
    }

    private fun percentOf(d: DownloadRow): Int? =
        if (d.bytesTotal > 0) ((d.bytesDone * 100) / d.bytesTotal).toInt().coerceIn(0, 100) else null

    private fun downloadText(d: DownloadRow): String {
        val pct = Format.percent(d.bytesDone, d.bytesTotal)
        return when {
            d.state == "paused" -> context.getString(R.string.plat_dl_paused, pct)
            d.state == "rebuilding" -> context.getString(R.string.plat_dl_rebuilding)
            d.waiting != null -> "$pct · ${waitingText(d.waiting)}"
            d.downRate > 0 -> listOfNotNull(pct, Format.rate(d.downRate), d.etaSecs?.let(Format::duration))
                .joinToString(" · ")
            else -> pct
        }
    }

    private fun waitingText(w: String): String = context.getString(
        when (w) {
            "no_peers" -> R.string.plat_wait_no_peers
            "not_held" -> R.string.plat_wait_not_held
            "busy" -> R.string.plat_wait_busy
            "not_answering" -> R.string.plat_wait_not_answering
            "metered" -> R.string.plat_wait_metered
            else -> R.string.plat_wait_other
        },
    )

    private fun endedText(d: DownloadRow): String = if (d.state == "done") {
        context.getString(R.string.plat_dl_done, Format.bytes(d.size ?: d.bytesTotal))
    } else {
        context.getString(R.string.plat_dl_failed, d.error ?: "")
    }

    private fun summaryText(t: Transfers, active: List<DownloadRow>): String {
        val count = context.resources.getQuantityString(R.plurals.plat_downloads_count, active.size, active.size)
        return if (t.downRate > 0) "$count · ↓ ${Format.rate(t.downRate)}" else count
    }

    private companion object {
        const val TAG = "szn-watch"
    }

    /**
     * A partial wake lock while bytes move out of sight: taken for a minute at a time, at most [BUDGET] in 24 hours
     * (Android vitals flag more than 2 hours a day).
     */
    private class WakeBudget(context: Context) {
        private val lock = context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "sazanami:transfers")
            .apply { setReferenceCounted(false) }
        private var dayStart = System.currentTimeMillis()
        private var usedMs = 0L
        private var since = 0L

        fun hold() {
            val now = System.currentTimeMillis()
            if (now - dayStart > 24.hours.inWholeMilliseconds) {
                dayStart = now
                usedMs = 0
            }
            if (since > 0) usedMs += now - since
            if (usedMs >= BUDGET.inWholeMilliseconds) {
                since = 0
                if (lock.isHeld) {
                    Log.i(TAG, "wake lock budget spent for today")
                    lock.release()
                }
                return
            }
            since = now
            lock.acquire(STEP.inWholeMilliseconds)
        }

        fun release() {
            if (since > 0) usedMs += System.currentTimeMillis() - since
            since = 0
            if (lock.isHeld) lock.release()
        }

        companion object {
            val BUDGET = 90.minutes
            val STEP = 1.minutes
        }
    }
}
