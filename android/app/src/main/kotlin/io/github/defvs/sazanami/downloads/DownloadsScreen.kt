package io.github.defvs.sazanami.downloads

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Upload
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.TriStateCheckbox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/** The Downloads tab's state: the rows, the node's rates, the covers, refreshed while the tab is on screen. */
class DownloadsVm(private val api: SznApi) : ViewModel() {
    var rows by mutableStateOf<List<TransferRow>>(emptyList())
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var status by mutableStateOf<TransferStatus?>(null)
        private set
    var loaded by mutableStateOf(false)
        private set

    /** Covers by release version (null: none, or not found). */
    val thumbs = mutableStateMapOf<String, String?>()

    /** The uploads last read. */
    private var uploads: List<Upload> = emptyList()

    /** Reads the downloads and uploads; a failed read (a busy node) keeps the rows shown, and the selection with them. */
    suspend fun refresh() {
        val d = api.get<DownloadsAnswer>("/api/downloads")
        api.get<UploadsAnswer>("/api/uploads").getOrNull()?.let { uploads = it.uploads }
        status = api.get<TransferStatus>("/api/status").getOrNull()
        when (d) {
            is ApiResult.Ok -> {
                rows = TransferRow.all(d.value.downloads, uploads)
                error = null
            }
            is ApiResult.Failure -> error = d.message
        }
        loaded = true
        for (v in rows.mapNotNull { it.release }.distinct()) {
            if (v in thumbs) continue
            thumbs[v] = null
            viewModelScope.launch {
                api.get<ReleaseAnswer>("/api/release/$v").getOrNull()?.thumb?.let { thumbs[v] = it }
            }
        }
    }

    /** Pauses, resumes or cancels downloads; the node's message on a failure. */
    suspend fun act(rows: List<TransferRow>, what: String): String? {
        var failed: String? = null
        for (r in rows) {
            val id = r.job?.id ?: continue
            val res = api.post<JsonObject>("/api/downloads/$id/$what")
            if (res is ApiResult.Failure) failed = res.message
        }
        refresh()
        return failed
    }

    suspend fun clearFinished(): String? {
        val res = api.post<JsonObject>("/api/downloads/clear")
        refresh()
        return (res as? ApiResult.Failure)?.message
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DownloadsScreen(nav: Navigator) {
    val services = LocalAppServices.current
    val vm: DownloadsVm = viewModel { DownloadsVm(services.api) }
    val nodeState by services.node.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var filter by rememberSaveable { mutableStateOf(TransferFilter.All) }
    var sort by rememberSaveable { mutableStateOf(TransferSort.Added) }
    val selected = remember { mutableStateListOf<String>() }
    var sheetFor by remember { mutableStateOf<String?>(null) }
    var cancelling by remember { mutableStateOf<List<TransferRow>>(emptyList()) }
    var menu by remember { mutableStateOf(false) }

    PollWhileStarted(nodeState, 1_000) { vm.refresh() }

    val rows = Transfers.view(vm.rows, filter, sort, descending = sort != TransferSort.Name)
    val counts = Transfers.counts(vm.rows)
    // A row gone (cleared, cancelled elsewhere) leaves the selection.
    selected.retainAll(vm.rows.map { it.key }.toSet())
    val chosen = vm.rows.filter { it.key in selected }
    val failMessage = stringResource(R.string.dl_open_failed, "%s")

    fun act(list: List<TransferRow>, what: String) {
        scope.launch { vm.act(list, what)?.let { snackbar.showSnackbar(it) } }
    }

    fun open(list: List<TransferRow>) {
        for (r in list) {
            val folder = r.openable ?: continue
            if (!openFolder(context, services.folders, folder)) scope.launch { snackbar.showSnackbar(failMessage.replace("%s", folder)) }
        }
    }

    Scaffold(
        topBar = {
            if (selected.isNotEmpty()) {
                SelectionBar(
                    rows = rows,
                    chosen = chosen,
                    onClose = { selected.clear() },
                    onAll = { all ->
                        selected.clear()
                        if (all) selected.addAll(rows.map { it.key })
                    },
                    onResume = { act(chosen.filter { it.canResume }, "resume") },
                    onPause = { act(chosen.filter { it.canPause }, "pause") },
                    onCancel = { cancelling = chosen.filter { it.canCancel } },
                    onOpen = { open(chosen) },
                )
            } else {
                TopAppBar(
                    title = {
                        Column {
                            Text(stringResource(R.string.tab_downloads))
                            Text(
                                statusLine(vm.status),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    },
                    actions = {
                        Box {
                            IconButton(onClick = { menu = true }, modifier = Modifier.testTag("dl-more")) {
                                Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.dl_more))
                            }
                            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.dl_clear_finished)) },
                                    enabled = vm.rows.any { it.finished },
                                    onClick = {
                                        menu = false
                                        scope.launch { vm.clearFinished()?.let { snackbar.showSnackbar(it) } }
                                    },
                                )
                                val dir = vm.status?.downloadDir
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.dl_open_folder)) },
                                    enabled = canOpen(services.folders, dir),
                                    onClick = {
                                        menu = false
                                        if (dir != null && !openFolder(context, services.folders, dir)) {
                                            scope.launch { snackbar.showSnackbar(failMessage.replace("%s", dir)) }
                                        }
                                    },
                                )
                                HorizontalDivider()
                                Text(
                                    stringResource(R.string.dl_sort),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                )
                                TransferSort.entries.forEach { s ->
                                    DropdownMenuItem(
                                        text = { Text(sortText(s)) },
                                        leadingIcon = {
                                            if (s == sort) Icon(Icons.Filled.Check, contentDescription = null)
                                            else Spacer(Modifier.size(24.dp))
                                        },
                                        onClick = {
                                            sort = s
                                            menu = false
                                        },
                                    )
                                }
                            }
                        }
                    },
                )
            }
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding)) {
            LazyRow(
                contentPadding = PaddingValues(horizontal = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(TransferFilter.entries, key = { it.name }) { f ->
                    FilterChip(
                        selected = f == filter,
                        onClick = { filter = f },
                        label = { Text(filterText(f, counts.getValue(f))) },
                        modifier = Modifier.testTag("dl-filter-${f.name.lowercase()}"),
                    )
                }
            }
            HorizontalDivider()
            val error = vm.error
            if (error != null && rows.isEmpty()) {
                Text(
                    error,
                    modifier = Modifier.padding(16.dp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LazyColumn(Modifier.fillMaxSize().testTag("dl-list")) {
                items(rows, key = { it.key }) { r ->
                    TransferItem(
                        row = r,
                        thumb = r.release?.let { vm.thumbs[it] },
                        selecting = selected.isNotEmpty(),
                        selected = r.key in selected,
                        onClick = {
                            if (selected.isNotEmpty()) {
                                if (r.key in selected) selected.remove(r.key) else selected.add(r.key)
                            } else {
                                nav.navigate(Route.DownloadJob(r.key))
                            }
                        },
                        onLongClick = { if (r.key !in selected) selected.add(r.key) },
                        onMore = { sheetFor = r.key },
                    )
                    HorizontalDivider()
                }
            }
        }
    }

    val sheetRow = vm.rows.firstOrNull { it.key == sheetFor }
    if (sheetRow != null) {
        RowSheet(
            row = sheetRow,
            thumb = sheetRow.release?.let { vm.thumbs[it] },
            onDismiss = { sheetFor = null },
            onResume = { act(listOf(sheetRow), "resume") },
            onPause = { act(listOf(sheetRow), "pause") },
            onCancel = { cancelling = listOf(sheetRow) },
            onOpen = { open(listOf(sheetRow)) },
            onRelease = { sheetRow.release?.let { nav.navigate(Route.Release(it)) } },
        )
    } else if (sheetFor != null) {
        sheetFor = null
    }

    if (cancelling.isNotEmpty()) {
        CancelDialog(
            rows = cancelling,
            onDismiss = { cancelling = emptyList() },
            onConfirm = {
                val list = cancelling
                cancelling = emptyList()
                selected.clear()
                act(list, "cancel")
            },
        )
    }
}

/** "4 peers · ↓ 1.23 MB/s · ↑ 310 kB/s", or Offline. */
@Composable
private fun statusLine(s: TransferStatus?): String {
    val net = s?.net ?: return stringResource(R.string.dl_offline)
    val zero = stringResource(R.string.dl_zero_rate)
    return listOf(
        pluralStringResource(R.plurals.dl_peers, net.connected, net.connected),
        "↓ " + DlFormat.speed(s.downRate).ifEmpty { zero },
        "↑ " + DlFormat.speed(s.upRate).ifEmpty { zero },
    ).joinToString(" · ")
}

@Composable
private fun filterText(f: TransferFilter, n: Int): String = when (f) {
    TransferFilter.All -> stringResource(R.string.dl_filter_all, n)
    TransferFilter.Downloading -> stringResource(R.string.dl_filter_downloading, n)
    TransferFilter.Paused -> stringResource(R.string.dl_filter_paused, n)
    TransferFilter.Done -> stringResource(R.string.dl_filter_done, n)
    TransferFilter.Failed -> stringResource(R.string.dl_filter_failed, n)
    TransferFilter.Cancelled -> stringResource(R.string.dl_filter_cancelled, n)
    TransferFilter.Uploading -> stringResource(R.string.dl_filter_uploading, n)
}

@Composable
private fun sortText(s: TransferSort): String = stringResource(
    when (s) {
        TransferSort.Added -> R.string.dl_sort_added
        TransferSort.Name -> R.string.dl_sort_name
        TransferSort.Size -> R.string.dl_sort_size
        TransferSort.Progress -> R.string.dl_sort_progress
        TransferSort.State -> R.string.dl_sort_state
        TransferSort.Down -> R.string.dl_sort_down
        TransferSort.Up -> R.string.dl_sort_up
    },
)

/** The state line under a row's name: direction, state word, speed, then ETA (download) or peers (upload). */
@Composable
fun rowLine(row: TransferRow): String {
    val parts = mutableListOf(stateText(row))
    if (row.isUpload) {
        if (row.state == "uploading") {
            DlFormat.speed(row.up).takeIf { it.isNotEmpty() }?.let { parts += it }
            parts += pluralStringResource(R.plurals.dl_peers, row.peers, row.peers)
        }
    } else if (row.state == "running") {
        DlFormat.speed(row.down).takeIf { it.isNotEmpty() }?.let { parts += it }
        if (row.down > 0) parts += DlFormat.eta(row.eta)
    }
    return parts.joinToString(" · ")
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TransferItem(
    row: TransferRow,
    thumb: String?,
    selecting: Boolean,
    selected: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
    onMore: () -> Unit,
) {
    val name = rowName(row)
    ListItem(
        modifier = Modifier
            .combinedClickable(onClick = onClick, onLongClick = onLongClick)
            .testTag("dl-row"),
        colors = if (selected) {
            androidx.compose.material3.ListItemDefaults.colors(
                containerColor = MaterialTheme.colorScheme.secondaryContainer,
            )
        } else {
            androidx.compose.material3.ListItemDefaults.colors()
        },
        leadingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (selecting) {
                    Checkbox(checked = selected, onCheckedChange = { onClick() })
                }
                Cover(thumb, name, 48.dp)
            }
        },
        headlineContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Spacer(Modifier.width(8.dp))
                Text(
                    DlFormat.size(row.size),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        supportingContent = {
            Column {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(
                        if (row.isUpload) Icons.Filled.Upload else Icons.Filled.Download,
                        contentDescription = stringResource(if (row.isUpload) R.string.dl_kind_upload else R.string.dl_download),
                        modifier = Modifier.size(14.dp),
                    )
                    Spacer(Modifier.width(4.dp))
                    Text(rowLine(row), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                val frac = row.fraction
                if (frac != null) {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
                        LinearProgressIndicator(
                            progress = { frac.toFloat() },
                            modifier = Modifier.weight(1f),
                            color = barColor(row.state),
                            drawStopIndicator = {},
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(DlFormat.percent(frac), style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
        },
        trailingContent = if (selecting) {
            null
        } else {
            {
                IconButton(onClick = onMore, modifier = Modifier.testTag("dl-row-more")) {
                    Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.dl_more))
                }
            }
        },
    )
}

/** Done in the primary colour, failed in the error colour, paused and cancelled muted. */
@Composable
fun barColor(state: String) = when (state) {
    "failed" -> MaterialTheme.colorScheme.error
    "paused", "cancelled" -> MaterialTheme.colorScheme.outline
    "done" -> MaterialTheme.colorScheme.tertiary
    else -> MaterialTheme.colorScheme.primary
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SelectionBar(
    rows: List<TransferRow>,
    chosen: List<TransferRow>,
    onClose: () -> Unit,
    onAll: (Boolean) -> Unit,
    onResume: () -> Unit,
    onPause: () -> Unit,
    onCancel: () -> Unit,
    onOpen: () -> Unit,
) {
    val all = when {
        chosen.isEmpty() -> ToggleableState.Off
        rows.all { r -> chosen.any { it.key == r.key } } -> ToggleableState.On
        else -> ToggleableState.Indeterminate
    }
    TopAppBar(
        colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
        navigationIcon = {
            IconButton(onClick = onClose) {
                Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.dl_close_selection))
            }
        },
        title = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                TriStateCheckbox(state = all, onClick = { onAll(all != ToggleableState.On) })
                Text(stringResource(R.string.dl_select_all), style = MaterialTheme.typography.titleMedium)
            }
        },
        actions = {
            BarAction(Icons.Filled.PlayArrow, R.string.dl_resume, chosen.any { it.canResume }, onResume)
            BarAction(Icons.Filled.Pause, R.string.dl_pause, chosen.any { it.canPause }, onPause)
            BarAction(Icons.Filled.Stop, R.string.dl_cancel, chosen.any { it.canCancel }, onCancel)
            BarAction(
                Icons.Filled.Folder,
                R.string.dl_open_folder,
                chosen.any { canOpen(LocalAppServices.current.folders, it.openable) },
                onOpen,
            )
        },
    )
}

@Composable
private fun BarAction(icon: ImageVector, label: Int, enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled) {
        Icon(icon, contentDescription = stringResource(label))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun RowSheet(
    row: TransferRow,
    thumb: String?,
    onDismiss: () -> Unit,
    onResume: () -> Unit,
    onPause: () -> Unit,
    onCancel: () -> Unit,
    onOpen: () -> Unit,
    onRelease: () -> Unit,
) {
    val name = rowName(row)
    ModalBottomSheet(onDismissRequest = onDismiss) {
        ListItem(
            leadingContent = { Cover(thumb, name, 40.dp) },
            headlineContent = { Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
            supportingContent = { Text(stateText(row)) },
        )
        HorizontalDivider()
        SheetItem(Icons.Filled.PlayArrow, R.string.dl_resume, row.canResume) { onDismiss(); onResume() }
        SheetItem(Icons.Filled.Pause, R.string.dl_pause, row.canPause) { onDismiss(); onPause() }
        SheetItem(Icons.Filled.Stop, R.string.dl_cancel, row.canCancel) { onDismiss(); onCancel() }
        HorizontalDivider()
        SheetItem(Icons.Filled.Folder, R.string.dl_open_folder, canOpen(LocalAppServices.current.folders, row.openable)) {
            onDismiss()
            onOpen()
        }
        SheetItem(Icons.AutoMirrored.Filled.KeyboardArrowRight, R.string.dl_open_release, row.release != null) {
            onDismiss()
            onRelease()
        }
        Spacer(Modifier.size(16.dp))
    }
}

@Composable
private fun SheetItem(icon: ImageVector, label: Int, enabled: Boolean, onClick: () -> Unit) {
    val alpha = if (enabled) 1f else 0.38f
    val color = MaterialTheme.colorScheme.onSurface.copy(alpha = alpha)
    ListItem(
        modifier = Modifier
            .fillMaxWidth()
            .let { if (enabled) it.clickable(onClick = onClick) else it },
        leadingContent = { Icon(icon, contentDescription = null, tint = color) },
        headlineContent = { Text(stringResource(label), color = color) },
    )
}

@Composable
private fun CancelDialog(rows: List<TransferRow>, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    val title = if (rows.size == 1) {
        stringResource(R.string.dl_cancel_q, rowName(rows[0]))
    } else {
        pluralStringResource(R.plurals.dl_cancel_many_q, rows.size, rows.size)
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(stringResource(R.string.dl_cancel_download)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.dl_cancel)) } },
    )
}
