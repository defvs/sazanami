package io.github.defvs.sazanami.review

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.downloads.DlFormat
import io.github.defvs.sazanami.downloads.HoldNode
import io.github.defvs.sazanami.downloads.kindText
import io.github.defvs.sazanami.downloads.roleText
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** A rip found in the library folders, as the Rips step shows it. */
data class Rip(
    val cand: Candidate,
    val looking: Boolean,
    val signers: List<String>,
    val error: String = "",
    val tick: Boolean = true,
)

/**
 * The first start's Rips step: once the library folders are read, the rips found in them (`GET
 * /api/import/candidates`), each looked up on the network (`POST /api/lookup`) to tell the ones already signed.
 */
class RipsVm(private val api: SznApi) : ViewModel() {
    /** Null while the folders are read. */
    var rips by mutableStateOf<List<Rip>?>(null)
        private set
    var folders by mutableStateOf<List<String>>(emptyList())
        private set
    var seen by mutableLongStateOf(0L)
        private set
    var error by mutableStateOf("")
        private set

    val looking: Boolean get() = rips.orEmpty().any { it.looking }
    val unsigned: Boolean get() = rips.orEmpty().any { !it.looking && it.signers.isEmpty() }
    val toSign: List<Rip> get() = rips.orEmpty().filter { !it.looking && it.signers.isEmpty() && it.tick }

    init {
        viewModelScope.launch { read() }
    }

    private suspend fun read() {
        // Until every library folder is read.
        while (true) {
            when (val r = api.get<LibraryView>("/api/library")) {
                is ApiResult.Ok -> {
                    val list = r.value.folders
                    folders = list.map { it.path }
                    seen = list.sumOf { it.scanning?.seen ?: 0 }
                    if (list.none { it.scanning != null || it.lastReport == null }) break
                }
                is ApiResult.Failure -> error = r.message
            }
            delay(600)
        }
        val all = when (val c = api.get<CandidatesView>("/api/import/candidates")) {
            is ApiResult.Ok -> c.value.candidates
            is ApiResult.Failure -> {
                error = c.message
                rips = emptyList()
                return
            }
        }
        val me = (api.get<IdentitiesAnswer>("/api/identities") as? ApiResult.Ok)?.value?.identities?.firstOrNull()
        val mine = me?.let { Person(it.key, it.fp, it.name).shown }.orEmpty()
        rips = all.filter { c -> folders.any { under(c.path, it) } }.map { c ->
            val known = c.imported && c.records.isNotEmpty()
            Rip(c, looking = !known, signers = if (known) listOf(mine) else emptyList())
        }
        lookUp()
    }

    /** Each rip not known here, looked up in turn. */
    private suspend fun lookUp() {
        val list = rips ?: return
        for (i in list.indices) {
            if (!list[i].looking) continue
            val next = when (val r = api.post<LookupAnswer, LookupPost>("/api/lookup", LookupPost(list[i].cand.pcmIds))) {
                is ApiResult.Ok -> list[i].copy(
                    looking = false,
                    signers = r.value.records.mapNotNull { it.author?.let { a -> a.name ?: a.fp } }.filter { it.isNotBlank() }.distinct(),
                )
                is ApiResult.Failure -> list[i].copy(looking = false, error = r.message)
            }
            set(i, next)
        }
    }

    private fun set(i: Int, rip: Rip) {
        rips = rips?.toMutableList()?.also { it[i] = rip }
    }

    fun tick(i: Int, on: Boolean) {
        rips?.getOrNull(i)?.let { set(i, it.copy(tick = on)) }
    }
}

/** The setup's page: a heading, its content scrolling, its buttons at the bottom (the setup steps' look). */
@Composable
fun SetupPage(buttons: @Composable RowScope.() -> Unit, content: @Composable ColumnScope.() -> Unit) {
    Scaffold { padding ->
        Column(Modifier.fillMaxSize().padding(padding).imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(
                Modifier.weight(1f).widthIn(max = 560.dp).fillMaxWidth().verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp, vertical = 16.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
                content = content,
            )
            Row(
                Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(horizontal = 24.dp, vertical = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) { buttons() }
        }
    }
}

@Composable
fun SetupRipsScreen(nav: Navigator) {
    val services = LocalAppServices.current
    val vm: RipsVm = viewModel(key = "setup-rips") { RipsVm(services.api) }
    val rips = vm.rips
    val where = vm.folders.singleOrNull()?.let { DlFormat.place(it) } ?: stringResource(R.string.rips_your_music)
    SetupPage(buttons = {
        if (!(rips != null && !vm.looking && !vm.unsigned)) {
            TextButton(onClick = { nav.finishSetup() }, modifier = Modifier.testTag("rips-skip")) { Text(stringResource(R.string.rips_skip)) }
        }
        Spacer(Modifier.weight(1f))
        if (vm.unsigned) {
            Button(
                onClick = { nav.navigate(SetupReview(vm.toSign.map { it.cand.path })) },
                enabled = !vm.looking && vm.toSign.isNotEmpty(),
                modifier = Modifier.testTag("rips-sign"),
            ) { Text(stringResource(R.string.rips_sign)) }
        } else if (rips != null && !vm.looking) {
            Button(onClick = { nav.finishSetup() }, modifier = Modifier.testTag("rips-continue")) { Text(stringResource(R.string.rips_continue)) }
        }
    }) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.rips_title), style = MaterialTheme.typography.headlineSmall)
            Text(stringResource(R.string.rips_public), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (rips == null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(32.dp))
                Spacer(Modifier.width(12.dp))
                Text(
                    if (vm.seen > 0) stringResource(R.string.rips_reading, where, pluralStringResource(R.plurals.dl_files, vm.seen.toInt(), vm.seen.toInt())) else where,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("rips-reading"),
                )
            }
        } else if (rips.isEmpty()) {
            Text(stringResource(R.string.rips_none, where), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        rips.orEmpty().forEachIndexed { i, r -> RipCard(r) { vm.tick(i, it) } }
        if (vm.error.isNotEmpty()) Text(vm.error, color = MaterialTheme.colorScheme.error)
    }
}

@Composable
private fun RipCard(r: Rip, onTick: (Boolean) -> Unit) {
    val c = r.cand
    val canTick = !r.looking && r.signers.isEmpty()
    OutlinedCard(Modifier.fillMaxWidth().clickable(enabled = canTick) { onTick(!r.tick) }.testTag("rip")) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = canTick && r.tick, onCheckedChange = onTick, enabled = canTick, modifier = Modifier.testTag("rip-tick"))
            Spacer(Modifier.width(8.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(baseName(c.path), style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                val kind = when (c.kind) {
                    "rip" -> stringResource(R.string.rips_cd)
                    "store" -> c.store?.takeIf { it.isNotBlank() }?.let { stringResource(R.string.rips_store_named, it) } ?: stringResource(R.string.rips_store)
                    else -> ""
                }
                val logs = when {
                    c.logs == 1 -> stringResource(R.string.rips_log)
                    c.logs > 1 -> pluralStringResource(R.plurals.rips_logs, c.logs, c.logs)
                    else -> ""
                }
                Text(
                    listOf(kind, pluralStringResource(R.plurals.dl_tracks, c.tracks, c.tracks), logs).filter { it.isNotEmpty() }.joinToString(" · "),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (r.signers.isNotEmpty()) {
                    Text(stringResource(R.string.rips_signed_by, r.signers.joinToString(", ")), color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.bodyMedium)
                }
                if (r.error.isNotEmpty()) Text(r.error, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
            }
            if (r.looking) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        }
    }
}

/** Opens one import for the setup's review (`POST /api/import`). */
class StartVm(private val api: SznApi, path: String) : ViewModel() {
    var id by mutableStateOf("")
        private set
    var error by mutableStateOf("")
        private set

    init {
        viewModelScope.launch {
            when (val r = api.post<ImportStarted, ImportPost>("/api/import", ImportPost(path = path))) {
                is ApiResult.Ok -> id = r.value.key
                is ApiResult.Failure -> error = r.message
            }
        }
    }
}

/** The setup's review of the first of [paths]; then the next one, or the end of the setup. */
@Composable
fun SetupReviewScreen(nav: Navigator, paths: List<String>) {
    val services = LocalAppServices.current
    val path = paths.firstOrNull()
    if (path == null) {
        LaunchedEffect(Unit) { nav.finishSetup() }
        return
    }
    val start: StartVm = viewModel(key = "setup-start:$path") { StartVm(services.api, path) }
    HoldNode("setup-review:$path")
    val next: () -> Unit = { if (paths.size > 1) nav.replace(SetupReview(paths.drop(1))) else nav.finishSetup() }
    if (start.id.isEmpty()) {
        SetupPage(buttons = {
            Spacer(Modifier.weight(1f))
            if (start.error.isNotEmpty()) TextButton(onClick = next) { Text(stringResource(R.string.rev_skip)) }
        }) {
            Text(stringResource(R.string.rev_setup_title), style = MaterialTheme.typography.headlineSmall)
            if (start.error.isNotEmpty()) Text(start.error, color = MaterialTheme.colorScheme.error) else CircularProgressIndicator()
        }
        return
    }
    val vm: ReviewVm = viewModel(key = "review:${start.id}") { ReviewVm(services.api, start.id) }
    SetupReviewPage(nav, vm, onDone = next)
}

@Composable
internal fun SetupReviewPage(nav: Navigator, vm: ReviewVm, onDone: () -> Unit) {
    val scope = rememberCoroutineScope()
    var editing by rememberSaveable { mutableStateOf(false) }
    val v = vm.v
    if (vm.signedPlain) {
        LaunchedEffect(Unit) {
            vm.signedShown()
            onDone()
        }
    }
    SetupPage(buttons = {
        OutlinedButton(onClick = { scope.launch { vm.discard(); onDone() } }, enabled = !vm.signing, modifier = Modifier.testTag("setup-review-skip")) {
            Text(stringResource(R.string.rev_skip))
        }
        Spacer(Modifier.weight(1f))
        // Not while the editor is open: its values are signed once saved. The signing runs in the view model (a
        // rotation does not cut it short); the setup moves on once it is done.
        Button(
            onClick = vm::signPlainHere,
            enabled = vm.ready && !vm.signing && !vm.blocked && !editing,
            modifier = Modifier.testTag("setup-review-sign"),
        ) { Text(stringResource(R.string.rev_sign)) }
    }) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.rev_setup_title), style = MaterialTheme.typography.headlineSmall)
            Text(stringResource(R.string.rev_setup_lead), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (v != null) LabelValue(stringResource(R.string.rev_field_path), reviewPlace(v.path))
        if (vm.loadError.isNotEmpty()) Text(vm.loadError, color = MaterialTheme.colorScheme.error)
        if (v == null || v.running) Text(stringResource(R.string.rev_reading), color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (v?.failed == true) Text(v.error ?: stringResource(R.string.rev_failed), color = MaterialTheme.colorScheme.error)
        if (v == null || !v.ready) return@SetupPage
        val r = v.release
        OutlinedCard(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (editing) {
                    SetupEditor(vm, onClose = { editing = false })
                } else {
                    Row(verticalAlignment = Alignment.Top) {
                        Text(r?.title.orEmpty(), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                        OutlinedButton(onClick = { editing = true }, modifier = Modifier.testTag("setup-review-edit")) { Text(stringResource(R.string.rev_edit)) }
                    }
                    if (!r?.artist.isNullOrBlank()) Text(r.artist.orEmpty(), color = MaterialTheme.colorScheme.onSurfaceVariant)
                    LabelValue(stringResource(R.string.rev_field_kind), listOfNotNull(kindText(r?.kind).takeIf { it.isNotEmpty() }, r?.digital?.store).joinToString(" · "))
                    LabelValue(stringResource(R.string.rev_field_date), r?.date.orEmpty())
                    LabelValue(stringResource(R.string.rev_field_label), r?.label.orEmpty())
                    LabelValue(stringResource(R.string.rev_field_catalog_short), r?.catalog.orEmpty())
                    LabelValue(stringResource(R.string.rev_field_event), r?.event.orEmpty())
                    LabelValue(stringResource(R.string.rev_field_folder), r?.folder.orEmpty())
                    LabelValue(stringResource(R.string.rev_field_comment), r?.comment.orEmpty())
                }
            }
        }

        Text(stringResource(R.string.rev_findings), style = MaterialTheme.typography.titleMedium)
        if (vm.findings.isEmpty()) Text(stringResource(R.string.rev_none), color = MaterialTheme.colorScheme.onSurfaceVariant)
        vm.findings.forEach { f ->
            Row(verticalAlignment = Alignment.Top) {
                SeverityBadge(f.severity)
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    Text(f.message.orEmpty(), style = MaterialTheme.typography.bodyMedium)
                    val file = f.file
                    if (file != null) {
                        val jumps = vm.hasText(file)
                        Text(
                            file + (f.span?.let { ":" + it.line } ?: ""),
                            style = MaterialTheme.typography.bodySmall,
                            color = if (jumps) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.clickable(enabled = jumps) { nav.navigate(ImportText(vm.id, file, f.span?.line ?: 0)) },
                        )
                    }
                }
            }
        }

        Text(stringResource(R.string.rev_tab_files), style = MaterialTheme.typography.titleMedium)
        Column {
            v.files.filter { it.path != null }.forEach { f ->
                val path = f.path!!
                Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(path, color = if (f.dropped) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface)
                        Text(
                            listOf(roleText(f.role), DlFormat.size(f.size)).filter { it.isNotEmpty() }.joinToString(" · ") +
                                if (f.dropped) " · " + stringResource(R.string.rev_dropped) else "",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (vm.hasText(path)) {
                        OutlinedButton(onClick = { nav.navigate(ImportText(vm.id, path)) }) { Text(stringResource(R.string.rev_view)) }
                        Spacer(Modifier.width(8.dp))
                    }
                    if (f.role != "audio") {
                        OutlinedButton(onClick = { vm.toggleDrop(path) }) {
                            Text(stringResource(if (f.dropped) R.string.rev_undo else R.string.rev_drop))
                        }
                    }
                }
                HorizontalDivider()
            }
        }

        Text(stringResource(R.string.rev_tracks), style = MaterialTheme.typography.titleMedium)
        if (v.tracks.isEmpty()) Text(stringResource(R.string.rev_none), color = MaterialTheme.colorScheme.onSurfaceVariant)
        Column {
            v.tracks.forEach { t ->
                Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        (if (v.discs > 1) "${t.disc}." else "") + t.n,
                        textAlign = TextAlign.End,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.width(32.dp),
                    )
                    Spacer(Modifier.width(12.dp))
                    Text(t.file.orEmpty(), modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                    Text(DlFormat.length(t.seconds), modifier = Modifier.padding(horizontal = 8.dp))
                    Text(t.crc32.orEmpty(), fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
                }
                HorizontalDivider()
            }
        }
        if (vm.actError.isNotEmpty()) Text(vm.actError, color = MaterialTheme.colorScheme.error)
    }
}

@Composable
private fun LabelValue(label: String, value: String) {
    if (value.isEmpty()) return
    Row {
        Text(label, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(96.dp))
        Text(value, modifier = Modifier.weight(1f))
    }
}

@Composable
fun SeverityBadge(severity: String) {
    val (_, tint) = severityIcon(severity)
    val color = if (severity == "info") MaterialTheme.colorScheme.onSurfaceVariant else tint
    Surface(shape = MaterialTheme.shapes.small, border = BorderStroke(1.dp, color), color = MaterialTheme.colorScheme.surface) {
        Text(severity, color = color, style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp))
    }
}

/** The release's fields, to correct before signing; Save sends the changed ones. */
@Composable
private fun SetupEditor(vm: ReviewVm, onClose: () -> Unit) {
    val r = vm.v?.release
    val keys = vm.fieldKeys + "comment"
    val typed = remember { mutableStateMapOf<String, String>().also { m -> keys.forEach { m[it] = r?.field(it).orEmpty() } } }
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    keys.forEach { k ->
        OutlinedTextField(
            value = typed[k].orEmpty(),
            onValueChange = { typed[k] = it },
            label = { Text(if (k == "catalog") stringResource(R.string.rev_field_catalog_short) else setupFieldLabel(k)) },
            singleLine = k != "comment",
            minLines = if (k == "comment") 3 else 1,
            modifier = Modifier.fillMaxWidth(),
        )
    }
    if (vm.actError.isNotEmpty()) Text(vm.actError, color = MaterialTheme.colorScheme.error)
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
        TextButton(onClick = onClose) { Text(stringResource(R.string.rev_cancel)) }
        Spacer(Modifier.width(8.dp))
        Button(onClick = {
            val set = keys.filter { typed[it].orEmpty() != r?.field(it).orEmpty() }.associateWith { typed[it].orEmpty() }
            if (set.isEmpty()) {
                onClose()
            } else {
                busy = true
                scope.launch {
                    if (vm.save(set)) onClose()
                    busy = false
                }
            }
        }, enabled = !busy) { Text(stringResource(R.string.rev_save)) }
    }
}

@Composable
private fun setupFieldLabel(key: String): String = stringResource(
    when (key) {
        "title" -> R.string.rev_field_title
        "artist" -> R.string.rev_field_artist
        "date" -> R.string.rev_field_date
        "label" -> R.string.rev_field_label
        "event" -> R.string.rev_field_event
        "folder" -> R.string.rev_field_folder
        "store" -> R.string.rev_field_store
        else -> R.string.rev_field_comment
    },
)
