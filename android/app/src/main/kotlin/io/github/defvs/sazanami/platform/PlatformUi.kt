package io.github.defvs.sazanami.platform

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.isSetUp
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.core.findActivity
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.nav.LocalCanPop
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.jsonPrimitive

// ---- The Permissions step of the first start -----------------------------------------------------------------

/**
 * The first start's Permissions step (prototype `setup-perms*`): notifications, the local network (Android 17),
 * background sharing, battery optimization; all optional. Skip and Continue both call [onDone] (each row acts at
 * once). The setup flow (ui-set) shows it as [Route.SetupPermissions]; a node set up before it was shown gets it once
 * when the tabs first show ([PlatformOverlays]).
 */
@Composable
fun PermissionsStep(onDone: () -> Unit) {
    val platform = LocalAppServices.current.platform
    val done = {
        platform.prefs.permissionsStepDone = true
        onDone()
    }
    val actions = rememberPermissionActions()
    val perms by platform.permissions.collectAsStateWithLifecycle()
    val keep by platform.prefs.keepSharing.collectAsStateWithLifecycle()
    Scaffold(
        bottomBar = {
            Surface {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .navigationBarsPadding()
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = done) { Text(stringResource(R.string.plat_skip)) }
                    Spacer(Modifier.weight(1f))
                    Button(onClick = done) { Text(stringResource(R.string.plat_continue)) }
                }
            }
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            Text(
                stringResource(R.string.plat_permissions),
                style = MaterialTheme.typography.headlineMedium,
                modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 24.dp, bottom = 12.dp),
            )
            NotificationsRow(perms, keep, actions)
            if (perms.lanApplies) LocalNetworkRow(perms, actions)
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            KeepSharingRow(keep) { platform.setKeepSharing(it) }
            BatteryRow(perms, keep, actions)
        }
    }
}

// ---- Settings › Background and battery -----------------------------------------------------------------------

/** Settings › Background and battery (prototype `set-bg*`). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BackgroundSettings(nav: Navigator) {
    val platform = LocalAppServices.current.platform
    val actions = rememberPermissionActions()
    val perms by platform.permissions.collectAsStateWithLifecycle()
    val keep by platform.prefs.keepSharing.collectAsStateWithLifecycle()
    val view by platform.network.view.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    // The node's setting; shown as last known while the node is not running.
    var wifiOnly by remember { mutableStateOf(platform.prefs.wifiOnly) }
    LaunchedEffect(view) { view?.let { wifiOnly = it.wifiOnly } }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.plat_background_title)) },
                navigationIcon = {
                    if (LocalCanPop.current) {
                        IconButton(onClick = { nav.back() }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            KeepSharingRow(keep) { platform.setKeepSharing(it) }
            SwitchRow(stringResource(R.string.plat_wifi_only), wifiOnly) { on ->
                wifiOnly = on
                scope.launch {
                    val r = platform.setWifiOnly(on)
                    if (r is ApiResult.Failure) {
                        wifiOnly = !on
                        snackbar.showSnackbar(r.message)
                    }
                }
            }
            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            BatteryRow(perms, keep, actions)
            NotificationsRow(perms, keep, actions)
            if (perms.lanApplies) LocalNetworkRow(perms, actions)
        }
    }
}

// ---- Rows ------------------------------------------------------------------------------------------------------

@Composable
private fun NotificationsRow(perms: PermissionState, keep: Boolean, actions: PermissionActions) {
    StatusRow(
        label = stringResource(R.string.plat_notifications),
        value = stringResource(if (perms.notifications) R.string.plat_allowed else R.string.plat_not_allowed),
        warn = keep && !perms.notifications,
        action = if (perms.notifications) null else stringResource(R.string.plat_allow),
        onAction = actions.askNotifications,
    )
}

@Composable
private fun LocalNetworkRow(perms: PermissionState, actions: PermissionActions) {
    StatusRow(
        label = stringResource(R.string.plat_local_network),
        value = stringResource(if (perms.lan) R.string.plat_allowed else R.string.plat_lan_not_allowed),
        warn = false,
        action = if (perms.lan) null else stringResource(R.string.plat_allow),
        onAction = actions.askLocalNetwork,
    )
}

@Composable
private fun KeepSharingRow(keep: Boolean, onChange: (Boolean) -> Unit) {
    SwitchRow(stringResource(R.string.plat_keep_sharing), keep, onChange)
}

@Composable
private fun BatteryRow(perms: PermissionState, keep: Boolean, actions: PermissionActions) {
    StatusRow(
        label = stringResource(R.string.plat_battery),
        value = stringResource(
            when {
                !perms.batteryOptimized -> R.string.plat_off
                keep -> R.string.plat_battery_on_warn
                else -> R.string.plat_on
            },
        ),
        warn = keep && perms.batteryOptimized,
        action = if (perms.batteryOptimized) stringResource(R.string.plat_turn_off) else null,
        onAction = actions.askBattery,
    )
}

@Composable
private fun StatusRow(label: String, value: String, warn: Boolean, action: String?, onAction: () -> Unit) {
    ListItem(
        supportingContent = {
            Text(
                value,
                color = if (warn) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        },
        trailingContent = action?.let { a -> { FilledTonalButton(onClick = onAction) { Text(a) } } },
    ) { Text(label) }
}

@Composable
private fun SwitchRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    ListItem(
        trailingContent = { Switch(checked = checked, onCheckedChange = null) },
        modifier = Modifier.toggleable(value = checked, role = Role.Switch, onValueChange = onChange),
    ) { Text(label) }
}

// ---- Asking ----------------------------------------------------------------------------------------------------

/** What the permission rows' buttons do. */
private class PermissionActions(
    val askNotifications: () -> Unit,
    val askLocalNetwork: () -> Unit,
    val askBattery: () -> Unit,
)

/**
 * The system questions: a permission asked in place the first time and after one refusal; after two (the system
 * stops asking), its page in the system settings. Each answer reads the permissions again.
 */
@Composable
private fun rememberPermissionActions(): PermissionActions {
    val platform = LocalAppServices.current.platform
    val context = LocalContext.current
    val refresh = { platform.refresh() }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { platform.refresh() }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { refresh() }
    val settings = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { refresh() }
    val openSettings = { i: Intent ->
        try {
            settings.launch(i)
        } catch (_: ActivityNotFoundException) {
            try {
                settings.launch(Battery.appSettingsIntent(context))
            } catch (_: ActivityNotFoundException) {
            }
        }
    }
    return remember(platform) {
        PermissionActions(
            askNotifications = {
                val activity = context.findActivity()
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && platform.canAskNotifications() &&
                    (
                        !platform.prefs.notificationsAsked ||
                            activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)
                        )
                ) {
                    platform.prefs.notificationsAsked = true
                    ask.launch(Manifest.permission.POST_NOTIFICATIONS)
                } else {
                    openSettings(
                        Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                            .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName),
                    )
                }
            },
            askLocalNetwork = {
                val activity = context.findActivity()
                if (!platform.prefs.lanAsked || activity.shouldShowRequestPermissionRationale(LocalNetwork.PERMISSION)) {
                    platform.prefs.lanAsked = true
                    ask.launch(LocalNetwork.PERMISSION)
                } else {
                    openSettings(Battery.appSettingsIntent(context))
                }
            },
            askBattery = {
                try {
                    settings.launch(Battery.requestIntent(context))
                } catch (_: ActivityNotFoundException) {
                    openSettings(Battery.settingsIntent())
                }
            },
        )
    }
}

// ---- In the shell ----------------------------------------------------------------------------------------------

/**
 * The platform's parts of the shell (AppShell calls it once, over the tabs): the Permissions step once for a node
 * set up without it, the first-Back offer, the Cancel question from a download's notification, and the question
 * before downloading on mobile data.
 */
@Composable
fun PlatformOverlays(navigator: Navigator) {
    val services = LocalAppServices.current
    val platform = services.platform
    val state by services.node.state.collectAsStateWithLifecycle()
    LaunchedEffect(navigator) {
        // Watches the stack too: leaving the setup flow clears the stacks, possibly after this composable came back.
        snapshotFlow { state.isSetUp && !navigator.inSetup && navigator.top != Route.SetupPermissions }
            .collect { due -> if (due && !platform.prefs.permissionsStepDone) navigator.navigate(Route.SetupPermissions) }
    }
    FirstBackOffer(navigator)
    CancelDownloadDialog()
    MobileDataDialog(state)
}

/**
 * The first time Back would leave the app (prototype `sys-leave`): "Keep sharing in the background?" Quit closes the
 * app and stops the node; Keep sharing turns background sharing on and leaves the app. Asked once, and only while
 * background sharing is off.
 */
@Composable
fun FirstBackOffer(navigator: Navigator) {
    val platform = LocalAppServices.current.platform
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val keep by platform.prefs.keepSharing.collectAsStateWithLifecycle()
    var shown by rememberSaveable { mutableStateOf(platform.prefs.backOfferShown) }
    var open by rememberSaveable { mutableStateOf(false) }
    BackHandler(enabled = !shown && !keep && !navigator.inSetup && !navigator.canGoBack) {
        shown = true
        platform.prefs.backOfferShown = true
        open = true
    }
    if (!open) return
    AlertDialog(
        onDismissRequest = { open = false },
        title = { Text(stringResource(R.string.plat_leave_title)) },
        dismissButton = {
            TextButton(onClick = {
                open = false
                scope.launch { platform.quit() }
            }) { Text(stringResource(R.string.plat_quit)) }
        },
        confirmButton = {
            TextButton(onClick = {
                open = false
                platform.setKeepSharing(true)
                context.findActivity().moveTaskToBack(true)
            }) { Text(stringResource(R.string.plat_keep_sharing_short)) }
        },
    )
}

/** "Cancel the download of …?", from a download notification's Cancel (prototype `sys-dl-cancel`). */
@Composable
private fun CancelDownloadDialog() {
    val platform = LocalAppServices.current.platform
    val ask by platform.cancelAsk.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val a = ask ?: return
    AlertDialog(
        onDismissRequest = { platform.cancelAsk.value = null },
        title = { Text(stringResource(R.string.plat_cancel_title, a.title)) },
        dismissButton = {
            TextButton(onClick = { platform.cancelAsk.value = null }) { Text(stringResource(R.string.plat_cancel)) }
        },
        confirmButton = {
            TextButton(onClick = {
                platform.cancelAsk.value = null
                scope.launch { platform.cancelDownload(a) }
            }) { Text(stringResource(R.string.plat_cancel_download)) }
        },
    )
}

/**
 * "Use mobile data?" while "Share and download on Wi-Fi only" holds downloads on a metered network: for downloads
 * that wait (`waiting` `metered`) and for a track that plays from peers (its preview is a download too). Asked again
 * for a new download or track, or on another network. This time allows them for the app session; Always turns
 * "Wi-Fi only" off.
 */
@Composable
private fun MobileDataDialog(node: NodeState) {
    val services = LocalAppServices.current
    val platform = services.platform
    val t by platform.transfers.state.collectAsStateWithLifecycle()
    val reported by platform.network.view.collectAsStateWithLifecycle()
    val playing by services.player.state.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    var answered by rememberSaveable { mutableStateOf(arrayListOf<String>()) }
    // The node's status, polled every 2 s, else its answer to the last report.
    val view = t.network ?: reported
    val net = view?.network ?: "?"
    val waiting = if (node !is NodeState.Running) emptyList() else buildList {
        t.downloads.filter { it.state == "running" && it.waiting == "metered" }.forEach { add("$net/dl/${it.id}") }
        val track = playing.current
        if (track != null && !track.held && playing.playing && view?.downloadsHeld == true) {
            add("$net/play/${track.pcmId}")
        }
    }
    if (waiting.all { it in answered }) return
    val answer = { answered = ArrayList(answered + waiting) }
    AlertDialog(
        onDismissRequest = answer,
        title = { Text(stringResource(R.string.plat_metered_title)) },
        dismissButton = {
            TextButton(onClick = answer) { Text(stringResource(R.string.plat_metered_wait)) }
        },
        confirmButton = {
            Row {
                TextButton(onClick = {
                    answer()
                    scope.launch {
                        platform.network.allowMeteredDownloads()
                        platform.transfers.pollSoon()
                    }
                }) { Text(stringResource(R.string.plat_metered_once)) }
                TextButton(onClick = {
                    answer()
                    scope.launch {
                        platform.setWifiOnly(false)
                        platform.transfers.pollSoon()
                    }
                }) { Text(stringResource(R.string.plat_metered_always)) }
            }
        },
    )
}

// ---- Restart ---------------------------------------------------------------------------------------------------

/**
 * Restart, for settings that take effect after a restart: restarts the node in place (background sharing and
 * downloads go on after it). Shows progress while the node stops and starts; [onRestarted] gets the outcome.
 */
@Composable
fun RestartButton(modifier: Modifier = Modifier, onRestarted: (Result<NodeState>) -> Unit = {}) {
    val platform = LocalAppServices.current.platform
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    FilledTonalButton(
        onClick = {
            busy = true
            scope.launch {
                val r = platform.restart()
                platform.node.awaitStarted()
                busy = false
                onRestarted(r)
            }
        },
        enabled = !busy,
        modifier = modifier,
    ) {
        if (busy) {
            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            Spacer(Modifier.width(8.dp))
        }
        Text(stringResource(if (busy) R.string.plat_restarting else R.string.plat_restart))
    }
}

/** "Takes effect after a restart." with [RestartButton], for a setting's supporting line. */
@Composable
fun RestartNote(modifier: Modifier = Modifier, onRestarted: (Result<NodeState>) -> Unit = {}) {
    Row(
        modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            stringResource(R.string.plat_restart_note),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f),
        )
        RestartButton(onRestarted = onRestarted)
    }
}

/** `GET /api/settings`, the parts a restart needs. */
@Serializable
data class SettingsAnswer(
    val settings: JsonObject = JsonObject(emptyMap()),
    val restart: List<String> = emptyList(),
    val pending: List<String> = emptyList(),
)

/**
 * A switch for a node setting that takes effect after a restart ([key], a boolean of `GET /api/settings`): when its
 * value differs from the one the node runs with, [RestartNote] shows under it.
 */
@Composable
fun RestartSettingSwitch(key: String, label: String) {
    val platform = LocalAppServices.current.platform
    val scope = rememberCoroutineScope()
    var answer by remember { mutableStateOf<SettingsAnswer?>(null) }
    val node by platform.node.state.collectAsStateWithLifecycle()
    LaunchedEffect(node) {
        if (node is NodeState.Running) answer = platform.node.api.get<SettingsAnswer>("/api/settings").let { (it as? ApiResult.Ok)?.value }
    }
    val a = answer
    val on = a?.settings?.get(key)?.jsonPrimitive?.booleanOrNull ?: false
    ListItem(
        supportingContent = if (a != null && key in a.pending) {
            {
                RestartNote(onRestarted = {
                    scope.launch { answer = (platform.node.api.get<SettingsAnswer>("/api/settings") as? ApiResult.Ok)?.value }
                })
            }
        } else {
            null
        },
        trailingContent = { Switch(checked = on, onCheckedChange = null, enabled = a != null) },
        modifier = Modifier.toggleable(value = on, enabled = a != null, role = Role.Switch) { v ->
            scope.launch {
                val r = platform.node.api.post<SettingsAnswer, Map<String, JsonPrimitive>>("/api/settings", mapOf(key to JsonPrimitive(v)))
                if (r is ApiResult.Ok) answer = r.value
            }
        },
    ) { Text(label) }
}
