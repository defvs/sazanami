package io.github.defvs.sazanami.review

import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.downloads.Cover
import io.github.defvs.sazanami.downloads.DlFormat
import io.github.defvs.sazanami.downloads.HoldNode
import io.github.defvs.sazanami.downloads.PickedImports
import io.github.defvs.sazanami.downloads.kindText
import io.github.defvs.sazanami.downloads.roleText
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.storage.Pickers
import kotlinx.coroutines.launch

/** The review of an import before it is signed: what was found, the release's fields, its files, its tags. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewScreen(nav: Navigator, id: String) {
    val services = LocalAppServices.current
    val vm: ReviewVm = viewModel(key = "review:$id") { ReviewVm(services.api, id) }
    // The import is on the node: kept running while the review is open, a picker over it included.
    HoldNode("review:$id")
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var tab by rememberSaveable { mutableIntStateOf(0) }
    var askDiscard by remember { mutableStateOf(false) }
    var askEveryone by remember { mutableStateOf(false) }
    // Back from the tag editor: the tags, and the fields and findings that follow them.
    LaunchedEffect(Unit) { vm.refresh() }
    // What was typed reaches the node before leaving (the import stays on the node).
    val leave: () -> Unit = { scope.launch { vm.flushNow(); nav.back() } }
    BackHandler(onBack = leave)

    val v = vm.v
    val title = vm.fieldNow("title").ifEmpty { v?.path?.let(::baseName).orEmpty() }.ifEmpty { stringResource(R.string.rev_title) }
    val signedText = signedMessage()
    val res = LocalResources.current
    // Signing runs in the view model: a rotation meanwhile does not cut it short; the screen then shows it and leaves.
    val sign: () -> Unit = {
        val path = vm.v?.path
        vm.signHere { path?.let { PickedImports.ended(services.api, services.folders, it) } }
    }
    vm.signed?.let { s ->
        LaunchedEffect(s) {
            Toast.makeText(context, signedText(s), Toast.LENGTH_LONG).show()
            vm.signedShown()
            nav.back()
        }
    }
    val proceed: () -> Unit = {
        if (vm.canSign) {
            if (vm.signFor.isEmpty() && !vm.editing && vm.folderGroups.isNotEmpty() && vm.hasGroups) askEveryone = true else sign()
        }
    }
    // A ZIP picked alone: the folder holding it is picked to be added, opened where the ZIP is when that is known.
    val holderPicker = rememberLauncherForActivityResult(Pickers.folder) { uri ->
        val p = vm.v?.path
        if (uri == null || p == null) return@rememberLauncherForActivityResult
        PickedImports.holder(context, services.folders, uri, PickedImports.zipPath(context, p)) { folder ->
            res.getString(R.string.rev_zip_not_in, baseName(p), DlFormat.place(folder))
        }.onSuccess {
            vm.shareAt = it
            proceed()
        }.onFailure { vm.actError = it.message.orEmpty() }
    }
    // Where a picked ZIP really is, when its provider says: loose in Download, its folder cannot be added.
    LaunchedEffect(v?.path) {
        val dir = v?.path?.let { PickedImports.zipPath(context, it) }?.substringBeforeLast('/')
        vm.zipLoose = dir?.takeIf { PickedImports.unpickable(context, it) }
    }
    val signAsked: () -> Unit = {
        val o = vm.offer
        if (vm.canSign && o != null && o.picked && vm.shareChecked && vm.shareAt == null) {
            val at = vm.v?.path?.let { PickedImports.zipPath(context, it) }?.substringBeforeLast('/')
            holderPicker.launch(at?.let { services.folders.initialUri(it) })
        } else {
            proceed()
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = leave) {
                        Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.rev_cancel))
                    }
                },
                title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
            )
        },
        bottomBar = { if (v != null && !v.failed) SignBar(vm, onDiscard = { askDiscard = true }, onCancel = leave, onSign = signAsked) },
    ) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding).imePadding().testTag("review")) {
            item { Head(vm) }
            if (vm.loadError.isNotEmpty() || v?.failed == true) {
                item {
                    Text(
                        vm.loadError.ifEmpty { v?.error ?: stringResource(R.string.rev_failed) },
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp).testTag("review-failure"),
                    )
                }
            }
            if (vm.ready && vm.findings.isNotEmpty()) {
                item {
                    FindingsCard(vm, onOpen = { f ->
                        if (vm.hasText(f.file)) nav.navigate(ImportText(id, f.file!!, f.span?.line ?: 0)) else tab = 1
                    })
                }
            }
            if (vm.ready) {
                item { Spacer(Modifier.height(8.dp)) }
                // The tabs stay under the top bar while a long Files or Tags list scrolls.
                stickyHeader(key = "tabs") {
                    PrimaryTabRow(selectedTabIndex = tab) {
                        listOf(R.string.rev_tab_release, R.string.rev_tab_files, R.string.rev_tab_tags).forEachIndexed { i, r ->
                            Tab(selected = tab == i, onClick = { tab = i }, text = { Text(stringResource(r)) }, modifier = Modifier.testTag("review-tab-$i"))
                        }
                    }
                }
                when (tab) {
                    0 -> item { Fields(vm) }
                    1 -> items(vm.v?.files.orEmpty().filter { it.path != null }, key = { "f:" + it.path }) { f ->
                        FileRow(vm, f, onView = { nav.navigate(ImportText(id, f.path!!)) })
                    }
                    else -> items(vm.tv?.files.orEmpty().filter { it.path != null }, key = { "t:" + it.path }) { f ->
                        TagRow(vm, f, onOpen = { nav.navigate(ReviewTags(id, f.path!!)) })
                    }
                }
            }
        }
    }

    if (askDiscard) {
        AlertDialog(
            onDismissRequest = { askDiscard = false },
            title = { Text(stringResource(R.string.rev_discard_q, v?.path?.let(::baseName).orEmpty())) },
            confirmButton = {
                TextButton(onClick = {
                    askDiscard = false
                    scope.launch {
                        val path = vm.v?.path
                        if (vm.discard()) {
                            path?.let { PickedImports.ended(services.api, services.folders, it) }
                            nav.back()
                        }
                    }
                }) { Text(stringResource(R.string.rev_discard)) }
            },
            dismissButton = { TextButton(onClick = { askDiscard = false }) { Text(stringResource(R.string.rev_cancel)) } },
        )
    }
    if (askEveryone) {
        val name = vm.fieldNow("title").ifEmpty { stringResource(R.string.rev_this_release) }
        AlertDialog(
            onDismissRequest = { askEveryone = false },
            title = { Text(stringResource(R.string.rev_everyone_q, name)) },
            text = { Text(stringResource(R.string.rev_everyone_detail, vm.folderGroups.map { vm.groupName(it) }.filter { it.isNotEmpty() }.joinToString(", "))) },
            confirmButton = {
                TextButton(onClick = {
                    askEveryone = false
                    sign()
                }) { Text(stringResource(R.string.rev_sign_everyone)) }
            },
            dismissButton = { TextButton(onClick = { askEveryone = false }) { Text(stringResource(R.string.rev_cancel)) } },
        )
    }
}

/** "Signed X." and which files keep their old tags. */
@Composable
private fun signedMessage(): (ReviewVm.Signed) -> String {
    val r = LocalResources.current
    return { s ->
        val head = r.getString(if (s.replacement) R.string.rev_signed_replacement else R.string.rev_signed, s.title)
        val kept = when (s.kept.size) {
            0 -> ""
            1 -> " " + r.getString(R.string.rev_keeps_tags, baseName(s.kept[0]))
            else -> " " + r.getQuantityString(R.plurals.rev_keep_tags, s.kept.size, s.kept.size)
        }
        head + kept
    }
}

/** A path as the review shows it: shared storage relative; a ZIP picked alone by its name ("" for its mount). */
fun reviewPlace(path: String): String = when {
    PickedImports.isPicked(path) -> path.removePrefix(PickedImports.PICKED).substringAfter('/', "")
    else -> DlFormat.place(path)
}

/** The folder a share box or warning names: for a ZIP picked alone, the ZIP ([importPath]), as its folder is unknown. */
fun sharePlace(folder: String, importPath: String?): String =
    if (PickedImports.isPicked(folder) && importPath != null) baseName(importPath) else reviewPlace(folder)

@Composable
private fun Head(vm: ReviewVm) {
    val v = vm.v
    Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.Top) {
        Cover(vm.cover, vm.fieldNow("title").ifEmpty { v?.path?.let(::baseName).orEmpty() }, 72.dp)
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val artist = vm.fieldNow("artist")
            if (artist.isNotEmpty()) Text(artist, style = MaterialTheme.typography.titleMedium)
            val facts = if (v == null || v.running) stringResource(R.string.rev_reading) else factsText(vm)
            if (facts.isNotEmpty()) {
                Text(facts, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.testTag("review-facts"))
            }
            val old = vm.old
            if (vm.editing && old != null) {
                Text(
                    stringResource(R.string.rev_signed_by, old.author?.shown.orEmpty(), DlFormat.day(old.ts)),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (v != null) {
                Text(
                    reviewPlace(v.path),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.MiddleEllipsis,
                )
            }
        }
    }
}

/** "CD · 12 tracks, 48 min · FLAC 16/44.1". */
@Composable
private fun factsText(vm: ReviewVm): String {
    val v = vm.v ?: return ""
    if (v.tracks.isEmpty()) return kindText(v.release?.kind)
    val formats = v.tracks.map { t ->
        listOf(vm.tagFile(t.file)?.format.orEmpty(), DlFormat.format(t.bits, t.rate)).filter { it.isNotEmpty() }.joinToString(" ")
    }.filter { it.isNotEmpty() }.distinct()
    val secs = v.tracks.sumOf { it.seconds }
    val discs = v.discs
    val counts = (if (discs > 1) pluralStringResource(R.plurals.rev_discs, discs, discs) + ", " else "") +
        pluralStringResource(R.plurals.dl_tracks, v.tracks.size, v.tracks.size) +
        (if (secs > 0) ", " + DlFormat.total(secs) else "")
    return listOf(kindText(v.release?.kind), counts, formats.joinToString(", ")).filter { it.isNotEmpty() }.joinToString(" · ")
}

@Composable
fun severityIcon(severity: String): Pair<ImageVector, Color> = when (severity) {
    "blocking" -> Icons.Filled.Error to MaterialTheme.colorScheme.error
    "warning" -> Icons.Filled.Warning to warnColor()
    "highlight" -> Icons.Filled.Info to warnColor()
    else -> Icons.Filled.Info to MaterialTheme.colorScheme.primary
}

/** Material has no warning colour: the tertiary role, which the theme keeps warm. */
@Composable
fun warnColor(): Color = MaterialTheme.colorScheme.tertiary

@Composable
private fun FindingsCard(vm: ReviewVm, onOpen: (Finding) -> Unit) {
    OutlinedCard(Modifier.fillMaxWidth().padding(horizontal = 16.dp).testTag("review-findings")) {
        Column(Modifier.heightIn(max = 320.dp)) {
            val rows = mutableListOf<@Composable () -> Unit>()
            vm.problems.forEach { f -> rows += { FindingRow(vm, f, onOpen) } }
            if (vm.personal.isNotEmpty()) {
                rows += {
                    val (icon, tint) = severityIcon("highlight")
                    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(12.dp))
                        Text(pluralStringResource(R.plurals.rev_things_to_check, vm.personal.size, vm.personal.size))
                        Spacer(Modifier.width(8.dp))
                        Text(
                            stringResource(if (vm.showPersonal) R.string.rev_hide else R.string.rev_show),
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.clickable { vm.showPersonal = !vm.showPersonal }.padding(4.dp).testTag("review-personal"),
                        )
                    }
                }
                if (vm.showPersonal) vm.personal.forEach { f -> rows += { FindingRow(vm, f, onOpen) } }
            }
            vm.notes.forEach { f -> rows += { FindingRow(vm, f, onOpen) } }
            Column(Modifier.verticalScrollIfNeeded()) {
                rows.forEachIndexed { i, r ->
                    if (i > 0) HorizontalDivider()
                    r()
                }
            }
        }
    }
}

@Composable
private fun Modifier.verticalScrollIfNeeded(): Modifier = this.then(Modifier.verticalScroll(rememberScrollState()))

@Composable
private fun FindingRow(vm: ReviewVm, f: Finding, onOpen: (Finding) -> Unit) {
    val gone = vm.file(f.file)?.dropped == true
    val (icon, tint) = severityIcon(f.severity)
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp).testTag("review-finding"), verticalAlignment = Alignment.Top) {
        Icon(icon, contentDescription = null, tint = tint.copy(alpha = if (gone) 0.4f else 1f), modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                f.message.orEmpty(),
                style = MaterialTheme.typography.bodyMedium,
                color = if (gone) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
            )
            val file = f.file
            if (file != null) {
                Text(
                    file + (f.span?.let { ":" + it.line } ?: ""),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                    modifier = Modifier.clickable(enabled = vm.file(file) != null) { onOpen(f) },
                )
            }
        }
    }
}

@Composable
private fun fieldLabel(key: String): String = stringResource(
    when (key) {
        "title" -> R.string.rev_field_title
        "artist" -> R.string.rev_field_artist
        "date" -> R.string.rev_field_date
        "label" -> R.string.rev_field_label
        "catalog" -> R.string.rev_field_catalog
        "event" -> R.string.rev_field_event
        "folder" -> R.string.rev_field_folder
        "store" -> R.string.rev_field_store
        else -> R.string.rev_field_comment
    },
)

@Composable
private fun Fields(vm: ReviewVm) {
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        (vm.fieldKeys + "comment").forEach { k ->
            OutlinedTextField(
                value = vm.fieldNow(k),
                onValueChange = { vm.fieldEdited(k, it) },
                label = { Text(fieldLabel(k)) },
                enabled = !vm.signing,
                singleLine = k != "comment",
                minLines = if (k == "comment") 3 else 1,
                modifier = Modifier.fillMaxWidth().testTag("review-field-$k"),
            )
        }
    }
}

@Composable
private fun FileRow(vm: ReviewVm, f: ImportFile, onView: () -> Unit) {
    val path = f.path ?: return
    val worst = vm.findings.firstOrNull { it.file == path && it.problem }
    val text = vm.hasText(path)
    ListItem(
        modifier = Modifier.clickable(enabled = text, onClick = onView).testTag("review-file"),
        headlineContent = {
            Text(
                path,
                color = if (f.dropped) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                maxLines = 2,
                overflow = TextOverflow.MiddleEllipsis,
            )
        },
        supportingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(listOf(roleText(f.role), DlFormat.size(f.size)).filter { it.isNotEmpty() }.joinToString(" · "))
                when {
                    f.dropped -> {
                        Text(" · ")
                        Icon(Icons.Filled.Delete, contentDescription = null, modifier = Modifier.size(14.dp))
                        Text(" " + stringResource(R.string.rev_dropped))
                    }
                    worst != null -> {
                        val (icon, tint) = severityIcon(worst.severity)
                        Text(" · ")
                        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(14.dp))
                        Text(" " + stringResource(if (worst.severity == "blocking") R.string.rev_blocking else R.string.rev_warning), color = tint)
                    }
                }
            }
        },
        trailingContent = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (text) {
                    OutlinedButton(onClick = onView) { Text(stringResource(R.string.rev_view)) }
                }
                if (f.role != "audio") {
                    OutlinedButton(onClick = { vm.toggleDrop(path) }, enabled = !vm.signing, modifier = Modifier.testTag("review-drop")) {
                        if (!f.dropped) {
                            Icon(Icons.Filled.Delete, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                        }
                        Text(stringResource(if (f.dropped) R.string.rev_keep else R.string.rev_drop))
                    }
                }
            }
        },
    )
    HorizontalDivider()
}

@Composable
private fun TagRow(vm: ReviewVm, f: TagFile, onOpen: () -> Unit) {
    val path = f.path ?: return
    val discs = vm.v?.discs ?: 1
    val number = when {
        f.tracks.size > 1 -> DlFormat.trackNo(f.tracks.first().disc, f.tracks.first().n, discs) + "–" +
            DlFormat.trackNo(f.tracks.last().disc, f.tracks.last().n, discs)
        f.n != null -> DlFormat.trackNo(f.disc ?: 1, f.n, discs)
        else -> ""
    }
    val title = f.value("TITLE").ifEmpty { if (f.image) f.value("ALBUM").ifEmpty { baseName(path) } else baseName(path) }
    val warn = (vm.writeFixes && !f.writable) || vm.findings.any { it.file == path && it.problem }
    ListItem(
        modifier = Modifier.clickable(onClick = onOpen).testTag("review-tagfile"),
        leadingContent = {
            Text(
                number,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.width(40.dp),
            )
        },
        headlineContent = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        supportingContent = { Text(f.value("ARTIST"), maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingContent = {
            when {
                warn -> Icon(Icons.Filled.Warning, contentDescription = stringResource(R.string.rev_warning), tint = warnColor())
                f.edited -> Icon(Icons.Filled.Edit, contentDescription = stringResource(R.string.rev_tag_edited), tint = MaterialTheme.colorScheme.primary)
            }
        },
    )
    HorizontalDivider()
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SignBar(vm: ReviewVm, onDiscard: () -> Unit, onCancel: () -> Unit, onSign: () -> Unit) {
    Surface(tonalElevation = 3.dp) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val offer = vm.offer
            val unshared = unsharedText(vm)
            if (unshared.isNotEmpty() && !(offer != null && vm.shareChecked)) {
                Row(verticalAlignment = Alignment.Top) {
                    Icon(Icons.Filled.Warning, contentDescription = null, tint = warnColor(), modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(unshared, style = MaterialTheme.typography.bodySmall, modifier = Modifier.testTag("review-unshared"))
                }
            }
            if (offer != null) {
                Row(
                    Modifier.fillMaxWidth().clickable(enabled = !vm.signing) { vm.shareChecked = !vm.shareChecked }.testTag("review-share"),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Checkbox(checked = vm.shareChecked, onCheckedChange = { vm.shareChecked = it }, enabled = !vm.signing)
                    Text(offerText(offer, vm.v?.path), style = MaterialTheme.typography.bodyMedium)
                }
            }
            if (vm.actError.isNotEmpty()) {
                Text(vm.actError, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.testTag("review-error"))
            }
            if (vm.ready) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.rev_sign_as), style = MaterialTheme.typography.bodyMedium)
                    Choice(
                        value = vm.identityName(vm.signingAs),
                        choices = vm.identities.map { it.key to vm.identityName(it.key) },
                        enabled = !vm.editing && !vm.signing && vm.signFor.isEmpty(),
                        onPick = { vm.signAs = it },
                        modifier = Modifier.weight(1f).testTag("review-as"),
                    )
                    if (vm.hasGroups) {
                        Text(stringResource(R.string.rev_for), style = MaterialTheme.typography.bodyMedium)
                        val everyone = stringResource(R.string.rev_everyone)
                        Choice(
                            value = if (vm.signFor.isEmpty()) everyone else vm.groupName(vm.signFor),
                            choices = listOf("" to everyone) + vm.joined.map { it.id to it.name },
                            enabled = !vm.editing && !vm.signing,
                            onPick = { vm.signFor = it },
                            modifier = Modifier.weight(1f).testTag("review-for"),
                        )
                    }
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (vm.canDiscard) {
                    OutlinedButton(onClick = onDiscard, enabled = !vm.signing, modifier = Modifier.testTag("review-discard")) {
                        Text(stringResource(R.string.rev_discard))
                    }
                }
                Spacer(Modifier.weight(1f))
                TextButton(onClick = onCancel) { Text(stringResource(R.string.rev_cancel)) }
                Spacer(Modifier.width(8.dp))
                Button(onClick = onSign, enabled = vm.canSign, modifier = Modifier.testTag("review-sign")) {
                    if (vm.signing) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    } else {
                        Icon(Icons.Filled.Edit, contentDescription = null, modifier = Modifier.size(18.dp))
                    }
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(if (vm.editing) R.string.rev_sign_replacement else R.string.rev_sign))
                }
            }
        }
    }
}

/** Who cannot download the release once signed, its folder not shared with them; "" for none. */
@Composable
private fun unsharedText(vm: ReviewVm): String {
    val v = vm.v ?: return ""
    if (!v.ready || v.edit) return ""
    if (vm.signFor.isNotEmpty()) {
        if (v.sharedWith?.groups?.contains(vm.signFor) == true) return ""
        return stringResource(R.string.rev_warn_group, vm.groupName(vm.signFor))
    }
    val s = v.sharing ?: return ""
    vm.zipLoose?.let { return stringResource(R.string.rev_warn_zip_loose, baseName(v.path), DlFormat.place(it)) }
    return if (s.library) stringResource(R.string.rev_warn_library, reviewPlace(s.folder))
    else stringResource(R.string.rev_warn_outside, sharePlace(s.folder, v.path))
}

@Composable
private fun offerText(o: ShareOffer, importPath: String?): String {
    val folder = sharePlace(o.folder, importPath)
    if (o.picked) {
        return if (o.kind == ShareOffer.Kind.AddGroup) stringResource(R.string.rev_share_add_zip_group, folder, o.group)
        else stringResource(R.string.rev_share_add_zip, folder)
    }
    val others = if (o.others > 0) pluralStringResource(R.plurals.rev_share_others, o.others, o.others) else ""
    return when (o.kind) {
        ShareOffer.Kind.ShareLibrary -> stringResource(R.string.rev_share_library, folder)
        ShareOffer.Kind.AddLibrary -> stringResource(R.string.rev_share_add, folder) + others
        ShareOffer.Kind.ShareLibraryGroup -> stringResource(R.string.rev_share_library_group, folder, o.group)
        ShareOffer.Kind.AddGroup -> stringResource(R.string.rev_share_add_group, folder, o.group) + others
    }
}

/** A choice of a few values, as an exposed drop-down menu. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Choice(value: String, choices: List<Pair<String, String>>, enabled: Boolean, onPick: (String) -> Unit, modifier: Modifier = Modifier) {
    var open by remember { mutableStateOf(false) }
    ExposedDropdownMenuBox(expanded = open && enabled, onExpandedChange = { if (enabled) open = it }, modifier = modifier) {
        OutlinedTextField(
            value = value,
            onValueChange = {},
            readOnly = true,
            enabled = enabled,
            singleLine = true,
            textStyle = MaterialTheme.typography.bodyMedium,
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = open) },
            modifier = Modifier.menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable).fillMaxWidth(),
        )
        ExposedDropdownMenu(expanded = open && enabled, onDismissRequest = { open = false }) {
            choices.forEach { (k, name) ->
                DropdownMenuItem(text = { Text(name) }, onClick = {
                    onPick(k)
                    open = false
                })
            }
        }
    }
}
