package io.github.defvs.sazanami.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.groups.GroupSummary
import io.github.defvs.sazanami.groups.GroupsAnswer
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

/** Whom a folder is shared with: "Everyone", its groups' names, both, or "Nobody". */
fun sharedWith(f: LibraryFolder, groups: List<GroupSummary>, everyone: String, nobody: String): String {
    val names = (if (f.shared) listOf(everyone) else emptyList()) +
        f.groups.map { id -> groups.firstOrNull { it.id == id }?.name ?: id.take(8) }
    return if (names.isEmpty()) nobody else names.joinToString(", ")
}

/**
 * Shares [f] with everyone ([shared]) and with the groups [groupIds]; the node's refusal, or null. The download
 * folder's public sharing is a setting of its own (`download_dir_shared`: the node sets the folder from it at each
 * start), so its groups change first, with its public sharing as it is, then the setting (as the desktop does).
 */
internal suspend fun shareFolder(
    api: SznApi,
    f: LibraryFolder,
    isDownloads: Boolean,
    shared: Boolean,
    groupIds: List<String>,
): String? {
    suspend fun add(shared: Boolean): String? {
        val r = api.post<JsonObject, LibraryAdd>("/api/library/add", LibraryAdd(f.path, shared, groupIds, scan = false))
        return (r as? ApiResult.Failure)?.message
    }
    if (!isDownloads) return add(shared)
    if (groupIds.sorted() != f.groups.sorted()) add(f.shared)?.let { return it }
    if (shared == f.shared) return null
    val r = api.post<SettingsAnswer, Map<String, JsonPrimitive>>(
        "/api/settings",
        mapOf("download_dir_shared" to JsonPrimitive(shared)),
    )
    return (r as? ApiResult.Failure)?.message
}

/** Whether a folder's grant is still needed: another folder of the node ([others]) is it, lies in it or holds it. */
internal fun grantNeeded(path: String, others: List<String>): Boolean =
    others.any { it == path || it.startsWith("$path/") || path.startsWith("$it/") }

/** Settings, Library folders: the folders, their sharing and scans; add, rescan, remove; the scanning settings. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FoldersPane(nav: Navigator) {
    val services = LocalAppServices.current
    val api = services.api
    val scope = rememberCoroutineScope()
    val library = rememberPolled(everyMs = 2000) { api.get<LibraryAnswer>("/api/library") }
    val settings = rememberPolled(everyMs = 0) { api.get<SettingsAnswer>("/api/settings") }
    val groupsP = rememberPolled(everyMs = 0) { api.get<GroupsAnswer>("/api/groups") }
    val groups = groupsP.value?.groups.orEmpty().filter { it.state == "joined" }
    var sheet by rememberOpen<LibraryFolder>()
    var removing by rememberOpen<LibraryFolder>()
    var publicAsk by rememberOpen<LibraryFolder>()
    var adding by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val everyone = stringResource(R.string.set_everyone)
    val nobody = stringResource(R.string.set_nobody)
    val downloads = settings.value?.downloadDir
    // The grants as state, so that a folder given access again redraws.
    val grants by services.folders.grants.collectAsState()
    val needing = remember(grants, library.value) {
        library.value?.folders.orEmpty().map { it.path }.filter { services.folders.needsAccess(it) }.toSet()
    }
    var granting by remember { mutableStateOf<String?>(null) }
    val pickThat = stringResource(R.string.set_pick_that_folder, shownPath(granting.orEmpty()))
    val grant = rememberFolderPicker { r ->
        val want = granting ?: return@rememberFolderPicker
        r.onSuccess { picked ->
            if (want == picked || want.startsWith("$picked/")) {
                error = null
                scope.launch {
                    api.post<JsonObject, PathBody>("/api/library/scan", PathBody(want))
                    library.reload()
                }
            } else {
                error = pickThat
            }
        }.onFailure { error = it.message }
    }

    // The node's folders whose grants stay (library folders, the download folder, the automatic backups'
    // folder); null while they are not known.
    fun nodeFolders(): List<String>? {
        val folders = library.value?.folders ?: return null
        val s = settings.value ?: return null
        val backupDir = (s.settings["backup_dir"] as? JsonPrimitive)?.contentOrNull
        return folders.map { it.path } + listOfNotNull(downloads, backupDir)
    }

    suspend fun share(f: LibraryFolder, shared: Boolean, groupIds: List<String>) {
        error = shareFolder(api, f, f.path == downloads, shared, groupIds)
        library.reload()
        settings.reload()
    }

    Scaffold(topBar = { SznTopBar(stringResource(R.string.set_folders), nav) }) { padding ->
        LazyColumn(Modifier.padding(padding)) {
            item {
                ListItem(
                    leadingContent = { Icon(Icons.Filled.Add, null) },
                    modifier = Modifier.clickable { adding = true },
                ) { Text(stringResource(R.string.set_add_folder)) }
                ErrorLine(error, Modifier.padding(horizontal = 16.dp))
                ErrorLine(library.failure?.message, Modifier.padding(horizontal = 16.dp))
            }
            items(library.value?.folders.orEmpty(), key = { it.path }) { f ->
                FolderRow(
                    f = f,
                    isDownloads = f.path == downloads,
                    shared = sharedWith(f, groups, everyone, nobody),
                    onMenu = { sheet = f },
                    onAllow = if (f.path in needing) {
                        {
                            granting = f.path
                            grant(f.path)
                        }
                    } else {
                        null
                    },
                )
            }
            item { ScanningSettings(api, settings) }
        }
    }

    sheet?.let { f ->
        ModalBottomSheet(onDismissRequest = { sheet = null }) {
            Text(
                shownPath(f.path),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 24.dp),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            SectionHeader(stringResource(R.string.set_shared_with), Modifier.padding(start = 8.dp))
            val current = library.value?.folders?.firstOrNull { it.path == f.path } ?: f
            CheckRow(everyone, current.shared) { on ->
                if (on && current.groups.isNotEmpty()) {
                    publicAsk = current
                } else {
                    scope.launch { share(current, on, current.groups) }
                }
            }
            if (groups.isNotEmpty()) {
                HorizontalDivider()
                groups.forEach { g ->
                    CheckRow(g.name, g.id in current.groups) { on ->
                        val ids = if (on) current.groups + g.id else current.groups - g.id
                        scope.launch { share(current, current.shared, ids) }
                    }
                }
                HorizontalDivider()
            }
            CheckRow(nobody, !current.shared && current.groups.isEmpty()) { on ->
                if (on) scope.launch { share(current, false, emptyList()) }
            }
            HorizontalDivider()
            ListItem(
                leadingContent = { Icon(Icons.Filled.Refresh, null) },
                colors = sheetItemColors(current.scanning == null),
                modifier = Modifier.clickable(enabled = current.scanning == null) {
                    sheet = null
                    scope.launch {
                        val r = api.post<JsonObject, PathBody>("/api/library/scan", PathBody(current.path))
                        error = (r as? ApiResult.Failure)?.message
                        library.reload()
                    }
                },
            ) { Text(stringResource(R.string.set_rescan)) }
            ListItem(
                leadingContent = { Icon(Icons.Filled.Delete, null) },
                colors = sheetItemColors(),
                modifier = Modifier
                    .clickable {
                        sheet = null
                        removing = current
                    }
                    .padding(bottom = 16.dp),
            ) { Text(stringResource(R.string.set_remove)) }
        }
    }

    removing?.let { f ->
        ConfirmDialog(
            title = stringResource(R.string.set_remove_folder_q, shownPath(f.path)),
            confirm = stringResource(R.string.set_remove),
            onDismiss = { removing = null },
            onConfirm = {
                scope.launch {
                    when (val r = api.post<JsonObject, PathBody>("/api/library/remove", PathBody(f.path))) {
                        is ApiResult.Ok -> {
                            // The grant stays while another folder of the node lies in it or holds it (the
                            // automatic backup copies' folder too).
                            val others = nodeFolders()?.filter { it != f.path }
                            if (others != null && !grantNeeded(f.path, others)) services.folders.release(f.path)
                            error = null
                        }
                        is ApiResult.Failure -> error = r.message
                    }
                    library.reload()
                }
            },
        )
    }

    publicAsk?.let { f ->
        ConfirmDialog(
            title = stringResource(R.string.set_share_everyone_q, f.path),
            detail = stringResource(R.string.set_shared_with_now, sharedWith(f, groups, everyone, nobody)),
            confirm = stringResource(R.string.set_share),
            onDismiss = { publicAsk = null },
            onConfirm = { scope.launch { share(f, true, f.groups) } },
        )
    }

    if (adding) {
        val unused: (String) -> Unit = { path ->
            val others = nodeFolders()
            if (others != null && !grantNeeded(path, others)) services.folders.release(path)
        }
        AddFolderDialog(api, groups, onUnused = unused, onDismiss = { adding = false }, onAdded = {
            adding = false
            library.reload()
        })
    }
}

@Composable
private fun FolderRow(f: LibraryFolder, isDownloads: Boolean, shared: String, onMenu: () -> Unit, onAllow: (() -> Unit)?) {
    val nobody = stringResource(R.string.set_nobody)
    ListItem(
        leadingContent = { Icon(Icons.Filled.Folder, null) },
        supportingContent = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    if (shared == nobody) {
                        stringResource(R.string.set_not_shared)
                    } else {
                        stringResource(R.string.set_shared_with_x, shared)
                    },
                )
                val s = f.scanning
                if (s != null) {
                    val pct = if (s.seen > 0) (100 * s.done / s.seen).toInt() else 0
                    Text(stringResource(R.string.set_scanning_pct, pct))
                    LinearProgressIndicator(
                        progress = { if (s.seen > 0) s.done.toFloat() / s.seen else 0f },
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(top = 4.dp),
                    )
                } else {
                    val facts = listOfNotNull(
                        stringResource(R.string.set_tracks_n, Fmt.count(f.tracks)),
                        Fmt.size(f.bytes),
                        f.lastScanMs?.let { stringResource(R.string.set_scanned_at, Fmt.stamp(it)) },
                    )
                    Text(facts.joinToString(" · "))
                }
                f.watchError?.let {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Filled.Warning, null, tint = MaterialTheme.colorScheme.error)
                        Text(it, color = MaterialTheme.colorScheme.error)
                    }
                }
                if (onAllow != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(
                            Icons.Filled.Warning,
                            null,
                            tint = MaterialTheme.colorScheme.error,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            stringResource(R.string.set_no_access),
                            color = MaterialTheme.colorScheme.error,
                            modifier = Modifier.padding(start = 6.dp),
                        )
                    }
                    // The label lines up with the text above (a text button pads its label by 12 dp).
                    TextButton(onClick = onAllow, modifier = Modifier.offset(x = (-12).dp)) {
                        Text(stringResource(R.string.set_allow_access))
                    }
                }
            }
        },
        trailingContent = {
            IconButton(onClick = onMenu) {
                Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.set_more))
            }
        },
        modifier = Modifier.clickable(onClick = onMenu),
    ) {
        Text(
            shownPath(f.path) + if (isDownloads) " " + stringResource(R.string.set_downloads_mark) else "",
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun CheckRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    ListItem(
        leadingContent = { Checkbox(checked = checked, onCheckedChange = null) },
        colors = sheetItemColors(),
        modifier = Modifier.toggleable(value = checked, role = Role.Checkbox, onValueChange = onChange),
    ) { Text(label) }
}

/**
 * "Add a library folder": the folder, picked, and whom it is shared with. [onUnused] gets each folder picked and not
 * added when the dialog goes (its grant may go too); [picker] is Android's folder picker ([rememberFolderPicker]).
 */
@Composable
internal fun AddFolderDialog(
    api: SznApi,
    groups: List<GroupSummary>,
    onUnused: (String) -> Unit,
    onDismiss: () -> Unit,
    onAdded: () -> Unit,
    picker: @Composable ((Result<String>) -> Unit) -> (String?) -> Unit = { rememberFolderPicker(it) },
) {
    val scope = rememberCoroutineScope()
    var path by remember { mutableStateOf("") }
    var shareIt by remember { mutableStateOf(true) }
    // With groups: "public", a group id, or "" for nobody.
    var with by remember { mutableStateOf("public") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    // Every folder picked, and whether the last one was added: the others are given back when the dialog goes.
    val picked = remember { mutableListOf<String>() }
    var added by remember { mutableStateOf(false) }
    val giveBack by rememberUpdatedState(onUnused)
    DisposableEffect(Unit) {
        onDispose {
            for (p in picked.distinct()) {
                if (!added || !(p == path || p.startsWith("$path/") || path.startsWith("$p/"))) giveBack(p)
            }
        }
    }
    val pick = picker { r ->
        r.onSuccess {
            picked += it
            path = it
            error = null
        }.onFailure { error = it.message }
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.set_add_folder_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = if (path.isEmpty()) "" else shownPath(path),
                    onValueChange = {},
                    readOnly = true,
                    label = { Text(stringResource(R.string.set_folder)) },
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedButton(onClick = { pick(defaultDownloadPath().substringBeforeLast('/')) }) {
                    Text(stringResource(R.string.set_choose))
                }
                if (groups.isEmpty()) {
                    Row(
                        Modifier.toggleable(value = shareIt, role = Role.Checkbox) { shareIt = it },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(checked = shareIt, onCheckedChange = null)
                        Text(stringResource(R.string.set_share_it), Modifier.padding(start = 8.dp))
                    }
                } else {
                    Text(stringResource(R.string.set_share_with), style = MaterialTheme.typography.labelLarge)
                    val options = listOf("public" to stringResource(R.string.set_everyone)) +
                        groups.map { it.id to it.name } + ("" to stringResource(R.string.set_nobody))
                    options.forEach { (id, label) ->
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .selectable(selected = with == id, role = Role.RadioButton) { with = id },
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(selected = with == id, onClick = null)
                            Text(label, Modifier.padding(start = 8.dp))
                        }
                    }
                }
                ErrorLine(error)
            }
        },
        confirmButton = {
            TextButton(
                enabled = path.isNotEmpty() && !busy,
                onClick = {
                    busy = true
                    scope.launch {
                        val body = if (groups.isEmpty()) {
                            LibraryAdd(path, shareIt, null, scan = true)
                        } else {
                            LibraryAdd(path, with == "public", listOfNotNull(with.takeIf { it != "public" && it.isNotEmpty() }), scan = true)
                        }
                        when (val r = api.post<JsonObject, LibraryAdd>("/api/library/add", body)) {
                            is ApiResult.Ok -> {
                                added = true
                                onAdded()
                            }
                            is ApiResult.Failure -> error = r.message
                        }
                        busy = false
                    }
                },
            ) { Text(stringResource(R.string.set_add)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.set_cancel)) } },
    )
}

/** The "Scanning" section: watch the folders, rescan every N minutes. */
@Composable
private fun ScanningSettings(api: SznApi, settings: Polled<SettingsAnswer>) {
    val s = settings.value ?: return
    Column {
        SectionHeader(stringResource(R.string.set_scanning))
        val node = remember(api) { NodeSettings(api, settings) }
        // No "watch" switch: nothing can watch below a folder grant; the app rescans quickly when it comes to the
        // foreground instead (docs/android/storage.md, Rescans).
        node.NumberRow(
            key = "rescan_minutes",
            label = stringResource(R.string.set_rescan_every),
            unit = stringResource(R.string.set_unit_min),
            zero = stringResource(R.string.set_never),
            range = 0.0..1440.0,
        )
    }
}
