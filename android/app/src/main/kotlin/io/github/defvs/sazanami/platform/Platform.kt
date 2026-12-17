package io.github.defvs.sazanami.platform

import android.Manifest
import android.app.Activity
import android.app.Application
import android.app.Notification
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import io.github.defvs.sazanami.BuildConfig
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.nav.NavRequests
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import java.lang.ref.WeakReference

/** The permissions and system states the Permissions step and Background and battery show. */
data class PermissionState(
    /** Notifications show (the permission on Android 13 and later, and the app's switch). */
    val notifications: Boolean = true,
    /** The local network permission applies on this phone (Android 17, the app targeting it). */
    val lanApplies: Boolean = false,
    /** The local network may be used. */
    val lan: Boolean = true,
    /** Android optimizes the app's battery use (the default). */
    val batteryOptimized: Boolean = true,
)

/** A download to cancel, asked from its notification. */
data class CancelAsk(val job: String, val title: String)

/**
 * The platform layer of the app (docs/android/platform.md, "Android: the platform layer"): when the node runs (the
 * app on screen, background sharing, downloads, the sync job, playback: [keeper]), what network it is on
 * ([network]), the notifications ([notifications], [transfers]), the permissions ([permissions]), Quit and Restart.
 * One instance, `AppServices.platform`, installed by the Application.
 */
class Platform internal constructor(
    val context: Context,
    val node: NodeController,
    private val navRequests: NavRequests,
) {
    /** The platform's coroutines: on the main thread, for the life of the process. */
    val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val prefs = PlatformPrefs(context)
    val notifications = Notifications(context)
    val keeper = NodeKeeper(node, scope)
    val network = NetworkMonitor(context, node, scope)
    val transfers = TransferWatcher(this)

    private val mutableVisible = MutableStateFlow(false)
    private val mutablePermissions = MutableStateFlow(PermissionState())
    private val activities = mutableListOf<WeakReference<Activity>>()

    /** Whether the app is on screen (an activity started). */
    val visible: StateFlow<Boolean> = mutableVisible.asStateFlow()

    /** The permissions now; [refresh] reads them again. */
    val permissions: StateFlow<PermissionState> = mutablePermissions.asStateFlow()

    /** Whether background sharing's service runs. */
    val sharing = MutableStateFlow(false)

    /** A download's Cancel tapped in its notification: the shell asks before cancelling. */
    val cancelAsk = MutableStateFlow<CancelAsk?>(null)

    /** The downloads' summary notification, null with no download active (the downloads job shows it). */
    internal val downloadsSummary = MutableStateFlow<Notification?>(null)

    /** Set by [quit] until the app comes back: nothing takes the node again meanwhile. */
    @Volatile
    internal var quitting = false
        private set

    /** Sets everything up (the Application's onCreate). */
    fun install(app: Application) {
        notifications.install()
        keeper.install()
        network.install()
        transfers.install()
        refresh()
        app.registerActivityLifecycleCallbacks(ActivityTracker())
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                quitting = false
                mutableVisible.value = true
                keeper.hold(Hold.VISIBLE)
                refresh()
                network.refresh()
                if (prefs.keepSharing.value && !NodeService.running) NodeService.start(context)
            }

            override fun onStop(owner: LifecycleOwner) {
                mutableVisible.value = false
                keeper.release(Hold.VISIBLE)
            }
        })
        // The sync job follows "Share and download on Wi-Fi only" (the node's setting, read from its network answer).
        SyncJobService.schedule(context, prefs.wifiOnly)
        scope.launch {
            network.view.filterNotNull().map { it.wifiOnly }.distinctUntilChanged().collectLatest { w ->
                prefs.wifiOnly = w
                SyncJobService.schedule(context, w)
            }
        }
        // The node's notification follows the node's state between polls (starting, stopped, failed).
        scope.launch {
            combine(node.state, sharing) { s, on -> s to on }.collectLatest { updateNodeNotification() }
        }
    }

    /** Reads the permissions and battery optimization again (after an answer, when the app comes back). */
    fun refresh() {
        mutablePermissions.value = PermissionState(
            notifications = notifications.allowed(),
            lanApplies = LocalNetwork.applies(context),
            lan = LocalNetwork.granted(context),
            batteryOptimized = Battery.optimized(context),
        )
        network.refresh()
    }

    /** Whether the notifications permission is a runtime question on this phone (Android 13 and later). */
    val notificationsAskable: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU

    /**
     * Turns background sharing on or off. On: the service starts now (call it while the app is visible); off: it
     * stops, and the node with it once nothing else needs it.
     */
    fun setKeepSharing(on: Boolean) {
        prefs.setKeepSharing(on)
        if (on) NodeService.start(context) else NodeService.stop(context)
    }

    /** "Share and download on Wi-Fi only" (the node's `wifi_only`); turning it on ends the session's mobile data. */
    suspend fun setWifiOnly(on: Boolean): ApiResult<JsonObject> {
        val r = node.api.post<JsonObject, Map<String, Boolean>>("/api/settings", mapOf("wifi_only" to on))
        if (r is ApiResult.Ok) {
            prefs.wifiOnly = on
            if (on) network.endMeteredAllowance()
            network.refreshView()
        }
        return r
    }

    /** Restarts the node (settings that take effect after a restart). */
    suspend fun restart(): Result<NodeState> {
        Log.i(TAG, "restarting the node")
        return node.restart()
    }

    /**
     * Quit: closes the app's screens, stops background sharing, the downloads job and the node, removes the
     * notifications. Background sharing stays on as a setting: it starts again the next time the app opens.
     */
    suspend fun quit() {
        Log.i(TAG, "quit")
        quitting = true
        activities.mapNotNull { it.get() }.forEach { it.finishAndRemoveTask() }
        NodeService.stop(context)
        DownloadCarrier.stop(context)
        downloadsSummary.value = null
        transfers.clearNotifications()
        notifications.cancel(Notifications.ID_NODE)
        network.endMeteredAllowance()
        keeper.stopAll()
    }

    /** The node's notification as things are now. */
    fun nodeNotification(): Notification = notifications.node(
        context.getString(R.string.plat_node_title),
        nodeText(),
    )

    /** Posts the node's notification again while background sharing runs. */
    fun updateNodeNotification() {
        if (sharing.value && !quitting) notifications.post(Notifications.ID_NODE, nodeNotification())
    }

    private fun nodeText(): String = when (val s = node.state.value) {
        is NodeState.Starting -> context.getString(R.string.plat_node_starting)
        is NodeState.Running -> {
            val t = transfers.state.value
            val v = t.network ?: network.view.value
            when {
                v == null || !v.reported -> context.getString(R.string.plat_node_starting)
                v.serving -> context.resources.getQuantityString(R.plurals.plat_node_rates, t.peers, t.peers,
                    Format.rate(t.downRate), Format.rate(t.upRate))
                v.kind == "none" -> context.getString(R.string.plat_node_no_network)
                v.dataSaver -> context.getString(R.string.plat_node_data_saver)
                v.metered == true && v.wifiOnly -> context.getString(R.string.plat_node_metered)
                else -> context.getString(R.string.plat_node_not_serving)
            }
        }
        is NodeState.Failed -> context.getString(R.string.plat_node_failed, s.message)
        else -> context.getString(R.string.plat_node_stopped)
    }

    /**
     * An intent from a notification (MainActivity passes each one): opens Downloads or a download's details, asks
     * before cancelling, resumes a paused download.
     */
    fun handleIntent(intent: Intent) {
        if (BuildConfig.DEBUG) debugHooks(intent)
        val open = intent.getStringExtra(Notifications.EXTRA_OPEN) ?: return
        val job = intent.getStringExtra(Notifications.EXTRA_JOB)
        when (open) {
            Notifications.OPEN_DOWNLOADS -> navRequests.open(Route.Downloads)
            Notifications.OPEN_JOB -> navRequests.open(if (job != null) Route.DownloadJob(job) else Route.Downloads)
        }
        intent.getStringExtra(Notifications.EXTRA_CANCEL)?.let {
            cancelAsk.value = CancelAsk(it, intent.getStringExtra(Notifications.EXTRA_TITLE).orEmpty())
        }
        if (job != null && intent.getBooleanExtra(Notifications.EXTRA_RESUME, false)) {
            scope.launch {
                node.awaitStarted()
                val r = node.api.post<JsonObject>("/api/downloads/$job/resume")
                if (r is ApiResult.Failure) Log.w(TAG, "resume $job: ${r.message}")
                transfers.pollSoon()
            }
        }
        // Handled once: not again after a configuration change.
        listOf(Notifications.EXTRA_OPEN, Notifications.EXTRA_JOB, Notifications.EXTRA_CANCEL, Notifications.EXTRA_TITLE,
            Notifications.EXTRA_RESUME).forEach(intent::removeExtra)
    }

    /**
     * Debug builds' test commands, as intent extras of the launcher activity (outcomes in logcat, tag `szn-platform`):
     * `szn.plat` `restart` opens the local network restart settings; `szn.plat.call` `<METHOD> <path>` (with
     * `szn.plat.body` `<json>`) calls the node's API once the node runs.
     */
    private fun debugHooks(intent: Intent) {
        if (intent.getStringExtra("szn.plat") == "restart") navRequests.open(PlatformRoute.NetworkRestart)
        intent.getStringExtra("szn.plat.call")?.let { call ->
            val method = call.substringBefore(' ').trim()
            val path = call.substringAfter(' ').trim()
            val body = intent.getStringExtra("szn.plat.body")
            scope.launch {
                node.awaitStarted()
                when (val r = node.api.raw(method, path, body)) {
                    is ApiResult.Ok -> Log.i(TAG, "call $call: ${r.value.status} ${r.value.body.decodeToString().take(3000)}")
                    is ApiResult.Failure -> Log.w(TAG, "call $call: ${r.message}")
                }
                transfers.pollSoon()
            }
        }
        listOf("szn.plat", "szn.plat.call", "szn.plat.body").forEach(intent::removeExtra)
    }

    /** Cancels the download [ask] names (the user confirmed). */
    suspend fun cancelDownload(ask: CancelAsk): ApiResult<JsonObject> {
        val r = node.api.post<JsonObject>("/api/downloads/${ask.job}/cancel")
        transfers.pollSoon()
        return r
    }

    /** Whether the user can be asked for the notifications permission in place (else: the system settings). */
    fun canAskNotifications(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
        android.content.pm.PackageManager.PERMISSION_GRANTED

    private inner class ActivityTracker : Application.ActivityLifecycleCallbacks {
        override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
            activities.removeAll { it.get() == null }
            activities += WeakReference(activity)
        }

        override fun onActivityDestroyed(activity: Activity) {
            activities.removeAll { it.get() == null || it.get() === activity }
        }

        override fun onActivityStarted(activity: Activity) = Unit
        override fun onActivityResumed(activity: Activity) = Unit
        override fun onActivityPaused(activity: Activity) = Unit
        override fun onActivityStopped(activity: Activity) = Unit
        override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
    }

    companion object {
        private const val TAG = "szn-platform"

        /** The app's platform, from any Context of the app. */
        fun of(context: Context): Platform = AppServices.of(context).platform
    }
}
