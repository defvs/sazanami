package io.github.defvs.sazanami.platform

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import android.util.Log
import androidx.core.content.ContextCompat
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.ffi.NodeState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlin.time.Duration.Companion.seconds

/** `POST /api/network` (SPEC §10, Network): what the phone's default network is. Absent fields are left as they were. */
@Serializable
data class NetworkReport(
    val kind: String? = null,
    val metered: Boolean? = null,
    @SerialName("data_saver") val dataSaver: Boolean? = null,
    @SerialName("lan_permission") val lanPermission: Boolean? = null,
    val network: String? = null,
    @SerialName("metered_downloads") val meteredDownloads: Boolean? = null,
)

/** `GET /api/network`: the report and what the node does on that network. */
@Serializable
data class NetworkView(
    val profile: String = "",
    @SerialName("wifi_only") val wifiOnly: Boolean = true,
    val reported: Boolean = false,
    val kind: String = "unknown",
    val metered: Boolean? = null,
    @SerialName("data_saver") val dataSaver: Boolean = false,
    @SerialName("lan_permission") val lanPermission: Boolean = true,
    val network: String? = null,
    @SerialName("metered_downloads") val meteredDownloads: Boolean = false,
    val serving: Boolean = true,
    @SerialName("downloads_held") val downloadsHeld: Boolean = false,
    val lan: Boolean = true,
    @SerialName("sync_interval_secs") val syncIntervalSecs: Long = 300,
    @SerialName("network_changes") val networkChanges: Long = 0,
)

/**
 * Tells the node which network the phone is on (docs/android/platform.md, "Phone networking"): the default
 * network's kind, whether it is metered, Data Saver, the local network permission, and an opaque name that changes
 * when the phone moves to another network. Reports go out 2 s after the last change (a flapping network makes one),
 * and at once each time the node starts. Holds Wi-Fi's multicast lock only while mDNS can work.
 */
@OptIn(FlowPreview::class)
class NetworkMonitor(
    private val context: Context,
    private val node: NodeController,
    private val scope: CoroutineScope,
) {
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private val wifi = context.applicationContext.getSystemService(WifiManager::class.java)
    private val device = MutableStateFlow(DeviceNetwork())
    private val answered = MutableStateFlow<NetworkView?>(null)
    private var multicast: WifiManager.MulticastLock? = null
    private var mdnsSetting = false

    /** What the node answered to the last report (null until the node runs). */
    val view: StateFlow<NetworkView?> = answered.asStateFlow()

    /** The phone's default network as the system says. */
    val network: StateFlow<DeviceNetwork> = device.asStateFlow()

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            device.value = DeviceNetwork(
                kind = kindOf(caps),
                metered = meteredOf(caps),
                name = network.networkHandle.toString(),
                dataSaver = dataSaver(),
                lanPermission = LocalNetwork.granted(context),
            )
        }

        override fun onLost(network: Network) {
            device.value = DeviceNetwork(
                kind = "none",
                metered = false,
                name = null,
                dataSaver = dataSaver(),
                lanPermission = LocalNetwork.granted(context),
            )
        }
    }

    private val dataSaverReceiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, intent: Intent) = refresh()
    }

    fun install() {
        cm.registerDefaultNetworkCallback(callback)
        ContextCompat.registerReceiver(
            context,
            dataSaverReceiver,
            IntentFilter(ConnectivityManager.ACTION_RESTRICT_BACKGROUND_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        val running = node.state.map { it is NodeState.Running }.distinctUntilChanged()
        scope.launch {
            // A new node (started or restarted) knows nothing yet: report at once; network changes after 2 s.
            combine(device.debounce(DEBOUNCE), running) { d, r -> d to r }.collectLatest { (d, r) ->
                if (r) report(d) else {
                    answered.value = null
                    multicastLock(false)
                }
            }
        }
        scope.launch {
            running.collectLatest { r ->
                if (r) mdnsSetting = readMdnsSetting()
            }
        }
    }

    /** Reads Data Saver and the local network permission again (after a permission answer, when the app comes back). */
    fun refresh() {
        device.value = device.value.copy(dataSaver = dataSaver(), lanPermission = LocalNetwork.granted(context))
    }

    /** Reads the node's network answer again (after a setting changed). */
    suspend fun refreshView() {
        (node.api.get<NetworkView>("/api/network") as? ApiResult.Ok)?.let { answered.value = it.value }
    }

    /**
     * Mobile data allowed for this app session ("This time"): sent with each report, so a node that stopped while
     * the app was away allows it again when it starts.
     */
    @Volatile
    private var meteredAllowed = false

    /** The user allowed downloads and playback on metered networks for this app session (`metered_downloads`). */
    suspend fun allowMeteredDownloads(): ApiResult<NetworkView> {
        meteredAllowed = true
        return post(NetworkReport(meteredDownloads = true))
    }

    /** Ends this session's allowance (Quit, or "Wi-Fi only" turned on again); tells a running node. */
    suspend fun endMeteredAllowance() {
        if (!meteredAllowed) return
        meteredAllowed = false
        if (node.state.value is NodeState.Running) post(NetworkReport(meteredDownloads = false))
    }

    private suspend fun report(d: DeviceNetwork) {
        val r = NetworkReport(
            kind = d.kind,
            metered = d.metered,
            dataSaver = d.dataSaver,
            lanPermission = d.lanPermission,
            network = d.name,
            meteredDownloads = if (meteredAllowed) true else null,
        )
        when (val a = post(r)) {
            is ApiResult.Ok -> {
                Log.i(TAG, "network: ${d.kind}${if (d.metered) ", metered" else ""}: serving ${a.value.serving}, " +
                    "downloads held ${a.value.downloadsHeld}, local network ${a.value.lan}")
                multicastLock(a.value.lan && d.kind == "wifi" && mdnsSetting)
            }
            is ApiResult.Failure -> Log.w(TAG, "network report: ${a.message}")
        }
    }

    private suspend fun post(r: NetworkReport): ApiResult<NetworkView> {
        val a = node.api.post<NetworkView, NetworkReport>("/api/network", r)
        if (a is ApiResult.Ok) answered.value = a.value
        return a
    }

    private suspend fun readMdnsSetting(): Boolean =
        (node.api.get<JsonObject>("/api/settings") as? ApiResult.Ok)?.value
            ?.get("settings")?.jsonObject?.get("mdns")?.jsonPrimitive?.booleanOrNull ?: false

    @Synchronized
    private fun multicastLock(on: Boolean) {
        val lock = multicast ?: wifi?.createMulticastLock("szn-mdns")?.also {
            it.setReferenceCounted(false)
            multicast = it
        } ?: return
        if (on && !lock.isHeld) lock.acquire() else if (!on && lock.isHeld) lock.release()
    }

    private fun dataSaver(): Boolean =
        cm.restrictBackgroundStatus == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED

    companion object {
        private const val TAG = "szn-net"
        private val DEBOUNCE = 2.seconds

        /** The kind of network, as `POST /api/network` takes it. */
        fun kindOf(caps: NetworkCapabilities): String = when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
            else -> "other"
        }

        /** Whether the system counts the network metered (a temporarily unmetered one is not). */
        fun meteredOf(caps: NetworkCapabilities): Boolean {
            if (caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) return false
            return !(Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
                caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_TEMPORARILY_NOT_METERED))
        }
    }
}

/** The phone's default network: what [NetworkMonitor] reports. */
data class DeviceNetwork(
    val kind: String = "unknown",
    val metered: Boolean = false,
    val name: String? = null,
    val dataSaver: Boolean = false,
    val lanPermission: Boolean = true,
)
