package io.github.defvs.sazanami.backup

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.ffi.BackupContents
import io.github.defvs.sazanami.ffi.backupNotSetWhy
import io.github.defvs.sazanami.ffi.backupSettingName
import io.github.defvs.sazanami.ffi.backupSystemName
import io.github.defvs.sazanami.platform.RestartButton
import io.github.defvs.sazanami.settings.ErrorLine
import io.github.defvs.sazanami.settings.Fmt
import io.github.defvs.sazanami.settings.LibraryAdd
import io.github.defvs.sazanami.settings.MonoText
import io.github.defvs.sazanami.settings.rememberFolderPicker
import io.github.defvs.sazanami.settings.shownPath
import io.github.defvs.sazanami.setup.Fact
import io.github.defvs.sazanami.setup.PassphraseField
import io.github.defvs.sazanami.setup.PickedField
import io.github.defvs.sazanami.setup.StepButtons
import io.github.defvs.sazanami.setup.StepHeading
import io.github.defvs.sazanami.setup.StepPage
import io.github.defvs.sazanami.setup.displayName
import io.github.defvs.sazanami.setup.keyFileLocked
import io.github.defvs.sazanami.setup.openDocument
import io.github.defvs.sazanami.setup.rememberOpenKeyFile
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// A restore, in three pages: the file (and the root key when none is in hand; with the root key in hand, when the file
// was made), what it holds and what to put back, then what came back. The words and passphrases live only in these
// pages' memory (never in routes, saved state or logs); the root key and the file stay in the node's library between
// the pages (Backups).

/**
 * A restore at the first start ([firstStart]: the root key is in hand from the setup, settings and library folders are
 * applied) or from Settings ([uri]: the file the user picked; settings and folders by a checkbox each). [onLeave]:
 * Cancel or Skip; [onDone]: after the report (its button shows busy meanwhile).
 */
@Composable
fun RestoreFlow(firstStart: Boolean, uri: String?, onLeave: () -> Unit, onDone: suspend () -> Unit) =
    RestoreFlow(LocalAppServices.current.backup, firstStart, uri, onLeave, onDone)

/** [RestoreFlow] on [backups] (the app's, or a test's). */
@Composable
internal fun RestoreFlow(backups: Backups, firstStart: Boolean, uri: String?, onLeave: () -> Unit, onDone: suspend () -> Unit) {
    val report by backups.lastRestore.collectAsStateWithLifecycle()
    // Set once Restore is pressed (kept across a rotation).
    var started by rememberSaveable { mutableStateOf(false) }
    // Set once Continue leaves the file page (the file may be open before: with the root key in hand, it opens at once).
    var opened by rememberSaveable { mutableStateOf(false) }
    val leave = {
        started = false
        backups.forget()
        if (firstStart) backups.dropBroughtBack()
        onLeave()
    }
    val r = report
    val c = backups.contents
    // The restore is made: Backups dropped the file it read once it ended well (a failed one leaves it open for another
    // try). The restore runs in Backups, so a page made again while it ran (a rotation) comes to the report too.
    val done = started && c == null
    // While the restore runs (from the press of Restore), Back does nothing: it would drop the file the restore reads,
    // which waits for the restore to end, on the main thread. Read from Backups when Back comes: a handler enabled at
    // the next frame would miss a Back right after the press, and a page made again (a rotation) keeps no flag of its
    // own.
    if (firstStart) BackHandler {} else BackHandler(enabled = !done) { if (!backups.restoring.value) leave() }
    when {
        done && r != null -> ReportPage(r, firstStart, onDone)
        c != null && opened -> ContentsPage(backups, c, firstStart, onLeave = leave) { started = true }
        else -> FilePage(backups, firstStart, uri, onLeave = leave) { opened = true }
    }
}

/**
 * The file: picked, or Android's backup's, with its size; then, with no root key in hand, the words or the root key
 * file. With the root key in hand the file is opened at once: when it was made shows here too.
 */
@Composable
private fun FilePage(backups: Backups, firstStart: Boolean, uri: String?, onLeave: () -> Unit, onOpened: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val picked = backups.picked
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var fromFile by rememberSaveable { mutableStateOf(false) }
    var words by remember { mutableStateOf("") }
    var keyFile by rememberSaveable { mutableStateOf<Uri?>(null) }
    var keyName by rememberSaveable { mutableStateOf("") }
    var locked by rememberSaveable { mutableStateOf<Boolean?>(null) }
    var pass by remember { mutableStateOf("") }
    val load = { u: Uri ->
        busy = true
        error = null
        scope.launch {
            backups.load(context, u).onFailure { error = it.message }
            busy = false
        }
    }
    LaunchedEffect(Unit) {
        backups.held()
        if (backups.picked != null) return@LaunchedEffect
        busy = true
        if (uri != null) {
            backups.load(context, uri.toUri()).onFailure { error = it.message }
        } else if (firstStart && backups.broughtBackPath != null) {
            backups.loadBroughtBack().onFailure { error = it.message }
        }
        busy = false
    }
    val contents = backups.contents
    // The root key in hand: the file taken in is opened at once (what it holds is counted, when it was made shown).
    LaunchedEffect(picked, backups.holdsRoot) {
        if (picked == null || !backups.holdsRoot || backups.contents != null) return@LaunchedEffect
        busy = true
        backups.openHeld().onFailure { error = it.message }
        busy = false
    }
    val pickFile = rememberOpenBackup { load(it) }
    val pickKey = rememberOpenKeyFile { u ->
        keyFile = u
        keyName = displayName(context, u)
        locked = null
        error = null
        scope.launch { keyFileLocked(context, u).onSuccess { locked = it }.onFailure { error = it.message } }
    }
    val needKey = !backups.holdsRoot
    val wordCount = words.trim().split(Regex("\\s+")).count { it.isNotEmpty() }
    val keyReady = !needKey || if (fromFile) keyFile != null && locked != null && (locked == false || pass.isNotEmpty()) else wordCount == 24
    StepPage(buttons = {
        StepButtons(
            left = stringResource(if (firstStart) R.string.setup_skip else R.string.set_cancel),
            onLeft = {
                words = ""
                pass = ""
                onLeave()
            },
            primary = stringResource(R.string.setup_continue),
            enabled = picked != null && keyReady,
            busy = busy,
            onPrimary = {
                if (contents != null) {
                    onOpened()
                    return@StepButtons
                }
                busy = true
                error = null
                scope.launch {
                    val r = when {
                        !needKey -> backups.openHeld()
                        fromFile -> runCatching { openDocument(context, keyFile!!, "r") }
                            .fold({ backups.openKeyFile(it, pass) }, { Result.failure(it) })
                        else -> backups.openWords(words.trim())
                    }
                    busy = false
                    r.onSuccess {
                        words = ""
                        pass = ""
                        onOpened()
                    }.onFailure { error = it.message }
                }
            },
        )
    }) {
        StepHeading(
            stringResource(R.string.bak_restore_title),
            if (firstStart) stringResource(R.string.bak_restore_line) else null,
        )
        PickedField(
            label = stringResource(R.string.bak_file),
            value = when {
                picked == null -> ""
                picked.android -> stringResource(R.string.bak_from_android)
                else -> picked.name
            },
            button = stringResource(R.string.setup_browse),
            onPick = pickFile,
            placeholder = stringResource(R.string.setup_not_chosen),
        )
        if (picked != null) Fact(stringResource(R.string.bak_size), Fmt.size(picked.file.size.toLong()))
        if (picked != null && contents != null) Fact(stringResource(R.string.bak_made), madeLine(contents.made.toLong(), contents.platform, contents.app))
        if (needKey && picked != null) {
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                SegmentedButton(
                    selected = !fromFile,
                    onClick = {
                        fromFile = false
                        keyFile = null
                        keyName = ""
                        pass = ""
                        error = null
                    },
                    shape = SegmentedButtonDefaults.itemShape(0, 2),
                ) { Text(stringResource(R.string.setup_recovery_words)) }
                SegmentedButton(
                    selected = fromFile,
                    onClick = {
                        fromFile = true
                        words = ""
                        error = null
                    },
                    shape = SegmentedButtonDefaults.itemShape(1, 2),
                ) { Text(stringResource(R.string.setup_root_key_file)) }
            }
            if (!fromFile) {
                OutlinedTextField(
                    value = words,
                    onValueChange = { words = it; error = null },
                    label = { Text(stringResource(R.string.setup_recovery_words)) },
                    supportingText = { Text(stringResource(R.string.setup_words_count, wordCount)) },
                    minLines = 4,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
                    // A password keyboard: no suggestions, no learning, no capitals.
                    keyboardOptions = KeyboardOptions(
                        keyboardType = KeyboardType.Password,
                        capitalization = KeyboardCapitalization.None,
                        autoCorrectEnabled = false,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
            } else {
                PickedField(
                    label = stringResource(R.string.setup_root_key_file),
                    value = keyName,
                    button = stringResource(R.string.setup_browse),
                    onPick = pickKey,
                )
                if (locked == true) PassphraseField(pass, { pass = it; error = null }, stringResource(R.string.setup_passphrase))
            }
        }
        ErrorLine(error)
    }
}

/** What the file holds, and what to put back. */
@Composable
private fun ContentsPage(
    backups: Backups,
    c: BackupContents,
    firstStart: Boolean,
    onLeave: () -> Unit,
    onStart: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var settings by rememberSaveable { mutableStateOf(false) }
    var folders by rememberSaveable { mutableStateOf(false) }
    var revoke by rememberSaveable { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // The restore runs (its buttons are disabled, Back does nothing).
    val busy by backups.restoring.collectAsStateWithLifecycle()
    StepPage(buttons = {
        StepButtons(
            left = stringResource(if (firstStart) R.string.setup_skip else R.string.set_cancel),
            onLeft = onLeave,
            primary = stringResource(R.string.setup_restore),
            busy = busy,
            onPrimary = {
                if (!backups.restoring.value) {
                    error = null
                    onStart()
                    // Started at once: the restore is under way (for Back) before this press returns. Its end (the
                    // report) comes through Backups; only a failure is told here.
                    scope.launch(start = CoroutineStart.UNDISPATCHED) {
                        // At the first start the node is new: its settings, folders and the app's preferences come back.
                        val all = firstStart
                        backups.restore(all || settings, all || folders, revoke, prefs = all || settings)
                            .onFailure { error = it.message }
                    }
                }
            },
        )
    }) {
        StepHeading(stringResource(R.string.bak_restore_title))
        Fact(stringResource(R.string.bak_made), madeLine(c.made.toLong(), c.platform, c.app))
        // At the first start the settings and the folders come back; else each by its checkbox, which counts them.
        Counts(
            listOf(
                R.string.bak_follows to c.follows,
                R.string.bak_limits to c.limits,
                R.string.bak_groups to c.groups,
                R.string.bak_identities to c.identities,
                R.string.bak_entries to c.entries,
            ) + if (firstStart) listOf(R.string.bak_settings to c.settings, R.string.bak_folders to c.folders) else emptyList(),
        )
        if (c.blobsLeftOut) Fact(stringResource(R.string.bak_small_files), stringResource(R.string.bak_left_out))
        Column {
            if (!firstStart) {
                CheckLine(pluralStringResource(R.plurals.bak_put_settings, c.settings.toInt(), Fmt.count(c.settings.toLong())), settings) {
                    settings = it
                }
                CheckLine(pluralStringResource(R.plurals.bak_put_folders, c.folders.toInt(), Fmt.count(c.folders.toLong())), folders) {
                    folders = it
                }
            }
            CheckLine(stringResource(R.string.bak_revoke_old), revoke) { revoke = it }
        }
        ErrorLine(error)
    }
}

/** What came back, the folders to pick again, the identities waiting for their root key, the devices revoked. */
@Composable
private fun ReportPage(r: RestoreReport, firstStart: Boolean, onDone: suspend () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    StepPage(buttons = {
        StepButtons(
            left = null,
            onLeft = {},
            primary = stringResource(if (firstStart) R.string.setup_continue else R.string.bak_done),
            busy = busy,
            onPrimary = {
                busy = true
                scope.launch {
                    onDone()
                    busy = false
                }
            },
        )
    }) {
        StepHeading(stringResource(R.string.bak_restored_title))
        ReportFacts(r)
    }
}

/** A restore's report as facts (the restore page, and the Backup page while the app runs). */
@Composable
fun ReportFacts(r: RestoreReport) {
    Fact(stringResource(R.string.bak_made), madeLine(r.made, r.platform, r.app))
    Fact(stringResource(R.string.bak_follows), stringResource(R.string.bak_n_of_m_added, Fmt.count(r.follows.added), Fmt.count(r.follows.inBackup)))
    if (r.limits.inBackup > 0) {
        Fact(stringResource(R.string.bak_limits), stringResource(R.string.bak_n_of_m_set, Fmt.count(r.limits.set), Fmt.count(r.limits.inBackup)))
    }
    if (r.groups.isNotEmpty()) Fact(stringResource(R.string.bak_groups), r.groups.joinToString(", ") { it.name.ifEmpty { it.id.take(8) } })
    val e = r.entries
    Fact(
        stringResource(R.string.bak_entries),
        listOfNotNull(
            stringResource(R.string.bak_n_of_m_here, Fmt.count(e.stored + e.known), Fmt.count(e.inBackup)),
            // Mostly as on the node the backup came from: entries of a revoked install that no keep list names.
            if (e.invalid > 0) stringResource(R.string.bak_n_invalid, Fmt.count(e.invalid)) else null,
            if (e.refused > 0) stringResource(R.string.bak_n_refused, Fmt.count(e.refused)) else null,
        ).joinToString(", "),
    )
    // Each setting by its name on the Settings pages (the desktop app's names); the folders to pick again are listed
    // below with the library folders.
    r.settings?.let { s ->
        Fact(
            stringResource(R.string.bak_settings),
            if (s.applied.isEmpty()) stringResource(R.string.bak_none_changed) else s.applied.joinToString(", ") { backupSettingName(it) },
        )
        val notSet = r.notSet
        if (notSet.isNotEmpty()) {
            Fact(stringResource(R.string.bak_not_set), notSet.joinToString("\n") { backupSettingName(it.key) + ": " + backupNotSetWhy(it.key, it.why) })
        }
        if (s.restart.isNotEmpty()) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Column(Modifier.weight(1f)) {
                    Fact(stringResource(R.string.bak_after_restart), s.restart.joinToString(", ") { backupSettingName(it) })
                }
                RestartButton()
            }
        }
    }
    PickAgain(r)
    if (r.waiting.isNotEmpty()) {
        Label(stringResource(R.string.bak_waiting))
        r.waiting.forEach { i ->
            Column {
                MonoText(Fmt.groups(i.fp))
                Text(
                    stringResource(R.string.bak_device_key, Fmt.groups(i.deviceFp)),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    fontFamily = FontFamily.Monospace,
                )
            }
        }
    }
    r.revoked?.let { rv ->
        Label(stringResource(R.string.bak_revoked))
        if (rv.isEmpty()) Text(stringResource(R.string.bak_revoked_none))
        rv.forEach { d ->
            Column {
                MonoText(Fmt.groups(d.deviceFp))
                Text(
                    if (d.entry == null) {
                        stringResource(R.string.bak_revoked_before)
                    } else {
                        pluralStringResource(R.plurals.bak_entries_kept, d.kept.toInt(), Fmt.count(d.kept))
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

/**
 * The report's folders to pick again (on a phone, every one), each by its old name with Choose…: the library folders,
 * then the download folder and the automatic copy's; and the library folders back. [inStep]: the first start's music
 * step, whose heading names the folders to pick again: they come first, without their label.
 */
@Composable
fun PickAgain(r: RestoreReport, inStep: Boolean = false) {
    // The app's services, read when a folder is picked (a report shown outside the app's shell, a test's, has
    // none).
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    var picking by remember { mutableStateOf<RestoredFolder?>(null) }
    val pick = rememberFolderPicker { res ->
        val old = picking ?: return@rememberFolderPicker
        res.onSuccess { path ->
            scope.launch {
                val services = AppServices.of(context)
                services.backup.running()
                val body = LibraryAdd(path, old.shared, r.groupsFor(old), scan = true)
                when (val a = services.api.post<JsonObject, LibraryAdd>("/api/library/add", body)) {
                    is ApiResult.Ok -> {
                        error = null
                        services.backup.picked(old.path)
                    }
                    is ApiResult.Failure -> error = a.message
                }
            }
        }.onFailure { error = it.message }
    }
    var pickingSetting by remember { mutableStateOf<SkippedSetting?>(null) }
    val pickSetting = rememberFolderPicker { res ->
        val old = pickingSetting ?: return@rememberFolderPicker
        res.onSuccess { path ->
            scope.launch {
                val services = AppServices.of(context)
                services.backup.running()
                // The automatic copy comes back on or off as it was, with its folder.
                val with = if (old.key == "backup_dir") r.settings?.skipped.orEmpty().filter { it.key == "backup_auto" } else emptyList()
                val body = mapOf<String, JsonElement>(old.key to JsonPrimitive(path)) + with.mapNotNull { s -> s.value?.let { s.key to it } }
                when (val a = services.api.post<JsonObject, Map<String, JsonElement>>("/api/settings", body)) {
                    is ApiResult.Ok -> {
                        error = null
                        services.backup.settingPicked(old.key, with.map { it.key })
                    }
                    is ApiResult.Failure -> error = a.message
                }
            }
        }.onFailure { error = it.message }
    }
    val back = r.folders.filter { it.state == "added" || it.state == "kept" }
    if (back.isNotEmpty() && !inStep) {
        Label(stringResource(R.string.bak_folders))
        back.forEach { f -> FolderLine(f, r, null) }
    }
    if (r.toPick.isNotEmpty() || r.settingsToPick.isNotEmpty()) {
        if (!inStep) Label(stringResource(R.string.bak_folders_pick))
        r.toPick.forEach { f ->
            FolderLine(f, r) {
                picking = f
                pick(f.path)
            }
        }
        r.settingsToPick.forEach { s ->
            val path = (s.value as JsonPrimitive).content
            val what = stringResource(if (s.key == "download_dir") R.string.setup_download_folder else R.string.bak_auto)
            PathLine(path, what) {
                pickingSetting = s
                pickSetting(path)
            }
        }
    }
    if (back.isNotEmpty() && inStep) {
        Label(stringResource(R.string.bak_folders))
        back.forEach { f -> FolderLine(f, r, null) }
    }
    ErrorLine(error)
}

/** A folder of the backup: its old name, whom it is shared with, and Choose… when it is to pick again. */
@Composable
private fun FolderLine(f: RestoredFolder, r: RestoreReport, onChoose: (() -> Unit)?) {
    val everyone = stringResource(R.string.set_everyone)
    val names = (if (f.shared) listOf(everyone) else emptyList()) +
        r.groupsFor(f).mapNotNull { id -> r.groups.firstOrNull { it.id == id }?.name }
    val sharing = stringResource(R.string.set_shared_with_x, names.ifEmpty { listOf(stringResource(R.string.set_nobody)) }.joinToString(", "))
    PathLine(f.path, sharing, onChoose)
}

/** A folder by its old name, a line under it, and Choose… when it is to pick again. */
@Composable
private fun PathLine(path: String, under: String, onChoose: (() -> Unit)?) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Column(Modifier.weight(1f)) {
            Text(shownPath(path), style = MaterialTheme.typography.bodyLarge)
            Text(under, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (onChoose != null) OutlinedButton(onClick = onChoose) { Text(stringResource(R.string.set_choose)) }
    }
}

/** A label over a list of the report. */
@Composable
private fun Label(text: String) {
    Text(text, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** Counts as label and number, two to a row. */
@Composable
private fun Counts(items: List<Pair<Int, ULong>>) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        items.chunked(2).forEach { row ->
            Row(Modifier.fillMaxWidth()) {
                row.forEach { (label, n) ->
                    Column(Modifier.weight(1f)) { Fact(stringResource(label), Fmt.count(n.toLong())) }
                }
                if (row.size == 1) Column(Modifier.weight(1f)) {}
            }
        }
    }
}

@Composable
private fun CheckLine(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .toggleable(value = checked, role = Role.Checkbox, onValueChange = onChange),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(checked = checked, onCheckedChange = null)
        Text(label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.padding(start = 12.dp))
    }
}

/** "2026-12-17 14:05, Android, Sazanami 0.4.0" (the system named as the desktop app names it). */
@Composable
fun madeLine(ms: Long, platform: String, app: String): String =
    stringResource(R.string.bak_made_line, Fmt.stamp(ms), systemNameOf(platform), app)

/** The system's name in [madeLine], the node's (tests, without the native library, put another). */
internal var systemNameOf: (String) -> String = { backupSystemName(it) }
