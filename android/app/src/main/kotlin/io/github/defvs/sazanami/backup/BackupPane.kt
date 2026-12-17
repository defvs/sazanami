package io.github.defvs.sazanami.backup

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.ffi.backupFileName
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.settings.ErrorLine
import io.github.defvs.sazanami.settings.Fmt
import io.github.defvs.sazanami.settings.LibraryAnswer
import io.github.defvs.sazanami.settings.NodeSettings
import io.github.defvs.sazanami.settings.Polled
import io.github.defvs.sazanami.settings.SectionHeader
import io.github.defvs.sazanami.settings.SettingsAnswer
import io.github.defvs.sazanami.settings.SznTopBar
import io.github.defvs.sazanami.settings.needsAccess
import io.github.defvs.sazanami.settings.rememberFolderPicker
import io.github.defvs.sazanami.settings.rememberPolled
import io.github.defvs.sazanami.settings.shownPath
import io.github.defvs.sazanami.setup.displayName
import io.github.defvs.sazanami.setup.openDocument
import io.github.defvs.sazanami.storage.FolderGrants
import io.github.defvs.sazanami.storage.Pickers
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull

/**
 * Settings, Backup: save a backup to a document, restore one, the automatic copy into a picked folder, the copy for
 * Android's backup, and the last restore's folders to pick again (while the app runs).
 */
@Composable
fun BackupPane(nav: Navigator) {
    val services = LocalAppServices.current
    val api = services.api
    val backups = services.backup
    val context = LocalContext.current
    val res = LocalResources.current
    val scope = rememberCoroutineScope()
    // The node stops while a picker covers the app: the page waits for it rather than show it stopped.
    val status = rememberPolled(everyMs = 5_000) {
        backups.running()
        api.get<BackupStatus>("/api/backup")
    }
    val settings = rememberPolled(everyMs = 0) {
        backups.running()
        api.get<SettingsAnswer>("/api/settings")
    }
    val s = remember(api) { NodeSettings(api, settings) }
    val report by backups.lastRestore.collectAsStateWithLifecycle()
    var saved by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val save = rememberSaveBackup { uri ->
        saving = true
        error = null
        saved = null
        scope.launch {
            backups.running()
            runCatching { openDocument(context, uri, "w") }
                .fold({ services.node.backupSave(it) }, { Result.failure(it) })
                .onSuccess { size -> saved = res.getString(R.string.bak_saved_line, displayName(context, uri), Fmt.size(size)) }
                .onFailure { e ->
                    error = e.message
                    // A document left empty by a failed save goes.
                    runCatching { DocumentsContract.deleteDocument(context.contentResolver, uri) }
                }
            saving = false
        }
    }
    val restore = rememberOpenBackup { uri -> nav.navigate(BackupRestore(uri.toString())) }
    Scaffold(topBar = { SznTopBar(stringResource(R.string.bak_backup), nav) }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            ErrorLine(status.failure?.message, Modifier.padding(horizontal = 16.dp))
            ListItem(
                supportingContent = if (saved != null || error != null) {
                    {
                        Column {
                            saved?.let { Text(it) }
                            ErrorLine(error)
                        }
                    }
                } else {
                    null
                },
                trailingContent = if (saving) {
                    { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) }
                } else {
                    null
                },
                modifier = Modifier.clickable(enabled = !saving) { save() },
            ) { Text(stringResource(R.string.bak_save)) }
            ListItem(modifier = Modifier.clickable { restore() }) { Text(stringResource(R.string.bak_restore)) }

            HorizontalDivider(Modifier.padding(vertical = 8.dp))
            val st = status.value
            AutoRows(api, s, settings, st, onChanged = { status.reload() })

            st?.system?.let { sys ->
                SectionHeader(stringResource(R.string.bak_android_backup))
                ListItem(
                    supportingContent = {
                        Column {
                            Text(madeOrNone(sys.last))
                            if (sys.last?.blobsLeftOut == true) Text(stringResource(R.string.bak_without_small_files))
                            ErrorLine(sys.error)
                        }
                    },
                ) { Text(stringResource(R.string.bak_last_copy)) }
            }

            report?.let { r ->
                SectionHeader(stringResource(R.string.bak_last_restore))
                Column(
                    Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) { ReportFacts(r) }
            }
        }
    }
}

/** The automatic copy: on or off, its folder, how many are kept, the last one and its error. */
@Composable
private fun AutoRows(api: SznApi, s: NodeSettings, settings: Polled<SettingsAnswer>, st: BackupStatus?, onChanged: () -> Unit) {
    val services = LocalAppServices.current
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    val auto = (s.value("backup_auto") as? JsonPrimitive)?.booleanOrNull
    val dir = (s.value("backup_dir") as? JsonPrimitive)?.contentOrNull?.takeIf { it.isNotEmpty() }
    val grants by services.folders.grants.collectAsState()
    val noAccess = remember(grants, dir) { dir != null && services.folders.needsAccess(dir) }
    val pick = rememberFolderPicker { r ->
        r.onSuccess { path ->
            scope.launch {
                services.backup.running()
                val old = dir
                // A folder chosen for the copies turns them on.
                val body = mapOf<String, JsonElement>("backup_dir" to JsonPrimitive(path), "backup_auto" to JsonPrimitive(true))
                when (val a = api.post<SettingsAnswer, Map<String, JsonElement>>("/api/settings", body)) {
                    is ApiResult.Ok -> {
                        error = null
                        if (old != null && old != path) releaseUnused(api, services.folders, old, path)
                        settings.value = a.value
                        onChanged()
                    }
                    is ApiResult.Failure -> error = a.message
                }
            }
        }.onFailure { error = it.message }
    }
    ListItem(
        supportingContent = s.refusal?.takeIf { it.first == "backup_auto" }?.let { { ErrorLine(it.second) } },
        trailingContent = { Switch(checked = auto == true, onCheckedChange = null, enabled = auto != null && dir != null) },
        modifier = Modifier.toggleable(value = auto == true, enabled = auto != null && dir != null, role = Role.Switch) { on ->
            scope.launch {
                s.set("backup_auto", JsonPrimitive(on))
                onChanged()
            }
        },
    ) { Text(stringResource(R.string.bak_auto)) }
    ListItem(
        supportingContent = {
            Column {
                Text(dir?.let { shownPath(it) } ?: stringResource(R.string.setup_not_chosen))
                // Choose… with the same folder gives the access back.
                if (noAccess) Text(stringResource(R.string.set_no_access), color = MaterialTheme.colorScheme.error)
                ErrorLine(error)
            }
        },
        trailingContent = { TextButton(onClick = { pick(dir) }) { Text(stringResource(R.string.set_choose)) } },
    ) { Text(stringResource(R.string.set_folder)) }
    s.NumberRow("backup_keep", stringResource(R.string.bak_keep), range = 1.0..1000.0)
    ListItem(
        supportingContent = {
            Column {
                Text(madeOrNone(st?.last))
                ErrorLine(st?.error)
            }
        },
    ) { Text(stringResource(R.string.bak_last_copy)) }
}

/** A copy's time and size, or "None yet". */
@Composable
private fun madeOrNone(m: BackupMade?): String =
    if (m == null) stringResource(R.string.bak_none_yet) else stringResource(R.string.bak_time_size, Fmt.stamp(m.time), Fmt.size(m.size))

/**
 * Gives back the grant of the copies' old folder unless a library folder, the download folder or the new copies'
 * folder lies in it or holds it.
 */
private suspend fun releaseUnused(api: SznApi, grants: FolderGrants, old: String, new: String) {
    val folders = api.get<LibraryAnswer>("/api/library").getOrNull()?.folders?.map { it.path } ?: return
    val download = api.get<SettingsAnswer>("/api/settings").getOrNull()?.downloadDir ?: return
    val others = folders + download + new
    if (others.none { it == old || it.startsWith("$old/") || old.startsWith("$it/") }) grants.release(old)
}

/** Android's save picker for a backup file, opening in Documents (as the root key file's). */
@Composable
fun rememberSaveBackup(onPicked: (Uri) -> Unit): () -> Unit {
    val picked by rememberUpdatedState(onPicked)
    val launcher = rememberLauncherForActivityResult(SaveBackup) { uri -> if (uri != null) picked(uri) }
    return { launcher.launch(backupFileName()) }
}

/** Android's open picker for a backup file (any type: providers give it none they know), opening in Documents. */
@Composable
fun rememberOpenBackup(onPicked: (Uri) -> Unit): () -> Unit {
    val picked by rememberUpdatedState(onPicked)
    val launcher = rememberLauncherForActivityResult(Pickers.keyFile) { uri -> if (uri != null) picked(uri) }
    return { launcher.launch(arrayOf("*/*")) }
}

private object SaveBackup : ActivityResultContracts.CreateDocument("application/octet-stream") {
    override fun createIntent(context: Context, input: String): Intent =
        super.createIntent(context, input).putExtra(DocumentsContract.EXTRA_INITIAL_URI, Pickers.documents())
}
