package io.github.defvs.sazanami.downloads

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TriStateCheckbox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.storage.Pickers
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

/** A track on the download page: its release and its row. */
data class PageTrack(val release: String, val track: ReleaseTrack) {
    val key: String get() = "$release/${track.pcmId}"
}

/** What extras a folder download writes. */
enum class ExtrasMode(val value: String) { Auto("auto"), All("all"), None("none"), Some("some") }

/** The extra kinds, in the order the page lists them. */
val EXTRA_KINDS = listOf("log", "cue", "playlist", "cover", "scan", "booklet", "other")

/** The name template's placeholders. */
val TEMPLATE_NAMES = listOf(
    "%artist%", "%albumartist%", "%album%", "%track%", "%tracknum%", "%disc%", "%label%", "%catalog%", "%date%", "%year%",
)

/**
 * The node's reason a template is refused, without the template itself (it is in the field above) or the list of
 * placeholders (the page shows them).
 */
fun templateReason(m: String?): String {
    val r = m.orEmpty().removePrefix("download_name: ").replace(Regex("^the name template \".*?\": "), "")
        .replace(Regex("; the placeholders are .*$"), "")
    return r.replaceFirstChar { it.uppercase() }
}

@Serializable
private data class GroupsAnswer(val groups: List<GroupSummary> = emptyList())

@Serializable
private data class GroupSummary(val id: String = "", val name: String = "", val folder: String? = null)

/**
 * The download page's state: one release ([single]) or tracks of several; the form as the desktop's download
 * window has it.
 */
class DownloadPageVm(
    private val api: SznApi,
    /** One release's id, or null for tracks of several. */
    val single: String?,
    /** The tracks asked for: pcm ids of [single] (empty: all), or (release, pcm) picks. */
    private val asked: List<Route.DownloadTracks.Pick>,
) : ViewModel() {
    val rels = mutableStateMapOf<String, ReleaseAnswer>()
    var tracks by mutableStateOf<List<PageTrack>>(emptyList())
        private set
    val checked = mutableStateMapOf<String, Boolean>()
    var baseDir by mutableStateOf("")
    var to by mutableStateOf("")
    var template by mutableStateOf(TextFieldValue(""))
    private var keptTemplate = ""
    var extras by mutableStateOf(ExtrasMode.Auto)
    val kinds = mutableStateMapOf<String, Boolean>()
    var embed by mutableStateOf(false)
    var corrections by mutableStateOf(false)
    var zip by mutableStateOf(false)
        private set
    var example by mutableStateOf("")
        private set
    var exampleError by mutableStateOf("")
        private set
    var loading by mutableStateOf(true)
        private set
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf("")
    private val groupFolders = mutableStateMapOf<String, String>()

    val multi: Boolean get() = single == null
    val release: ReleaseAnswer? get() = single?.let { rels[it] }

    /** The group of a single release's record, if any: (name, its folder). */
    val group: Pair<String, String>?
        get() {
            val r = release ?: return null
            val id = r.groupId ?: return null
            return (r.groupName ?: "") to (groupFolders[id] ?: "")
        }

    val picked: List<PageTrack> get() = tracks.filter { checked[it.key] == true }
    val releaseIds: List<String> get() = picked.map { it.release }.distinct()

    /** A ZIP is the whole release, its other files with it. */
    val bytes: Long
        get() = if (zip && release != null) release?.size ?: 0 else picked.sumOf { it.track.size ?: 0 }

    /** The kinds of extra files the releases here have, in [EXTRA_KINDS] order. */
    val kindsHere: List<String>
        get() {
            val list = if (multi) releaseIds.mapNotNull { rels[it] } else listOfNotNull(release)
            val roles = list.flatMap { r -> r.files.map { it.role } }.toSet()
            return EXTRA_KINDS.filter { it in roles }
        }

    val fixes: List<Correction> get() = if (multi) emptyList() else release?.corrections.orEmpty()

    init {
        viewModelScope.launch { load() }
    }

    private suspend fun load() {
        when (val s = api.get<SettingsAnswer>("/api/settings")) {
            is ApiResult.Ok -> defaults(s.value.settings)
            is ApiResult.Failure -> error = s.message
        }
        (api.get<GroupsAnswer>("/api/groups") as? ApiResult.Ok)?.value?.groups?.forEach { g ->
            g.folder?.let { groupFolders[g.id] = it }
        }
        if (single != null) {
            when (val r = api.get<ReleaseAnswer>("/api/release/$single")) {
                is ApiResult.Ok -> {
                    rels[single] = r.value
                    val want = asked.map { it.pcm }.toSet()
                    tracks = r.value.allTracks.map { PageTrack(single, it) }
                    tracks.forEach { checked[it.key] = want.isEmpty() || it.track.pcmId in want }
                }
                is ApiResult.Failure -> error = r.message
            }
        } else {
            val list = mutableListOf<PageTrack>()
            for (id in asked.map { it.release }.distinct()) {
                when (val r = api.get<ReleaseAnswer>("/api/release/$id")) {
                    is ApiResult.Ok -> {
                        rels[id] = r.value
                        val want = asked.filter { it.release == id }.map { it.pcm }
                        // In the order asked.
                        for (p in want) r.value.allTracks.firstOrNull { it.pcmId == p }?.let { list += PageTrack(id, it) }
                    }
                    is ApiResult.Failure -> error = listOf(error, r.message).filter { it.isNotBlank() }.joinToString("\n")
                }
            }
            tracks = list
            list.forEach { checked[it.key] = true }
        }
        place()
        loading = false
    }

    private fun defaults(s: DownloadSettings) {
        baseDir = s.downloadDir.orEmpty()
        template = TextFieldValue(s.downloadName.orEmpty())
        val e = s.downloadExtras ?: "auto"
        val mode = ExtrasMode.entries.firstOrNull { it.value == e && it != ExtrasMode.Some }
        if (mode != null) {
            extras = mode
        } else {
            extras = ExtrasMode.Some
            e.split(",").map { it.trim() }.filter { it.isNotEmpty() }.forEach { kinds[it] = true }
        }
        embed = s.downloadEmbedCover
        corrections = s.downloadApplyCorrections
    }

    /** Save to: a group's folder for a group's release (the node puts it there), else the download folder. */
    private fun place() {
        to = group?.second ?: baseDir
    }

    /** A ZIP keeps the original layout: the template is put aside while it is ticked, and every track is ticked. */
    fun chooseZip(on: Boolean) {
        if (on == zip) return
        zip = on
        if (on) {
            keptTemplate = template.text
            template = TextFieldValue("")
            tracks.forEach { checked[it.key] = true }
        } else if (keptTemplate.isNotEmpty()) {
            template = TextFieldValue(keptTemplate, TextRange(keptTemplate.length))
            keptTemplate = ""
        }
    }

    fun insert(name: String) {
        val t = template
        val text = t.text.replaceRange(t.selection.min, t.selection.max, name)
        template = TextFieldValue(text, TextRange(t.selection.min + name.length))
    }

    fun checkAll(on: Boolean) = tracks.forEach { checked[it.key] = on }

    /** What `get` takes for one release's tracks: none for all of them. */
    private fun chosen(id: String): List<String> {
        val mine = picked.filter { it.release == id }.map { it.track.pcmId }
        val total = rels[id]?.let { it.tracks ?: it.allTracks.size } ?: -1
        return if (mine.size == total) emptyList() else mine
    }

    private fun extrasValue(): String =
        if (extras == ExtrasMode.Some) EXTRA_KINDS.filter { kinds[it] == true }.joinToString(",").ifEmpty { "none" } else extras.value

    private fun target(id: String): Pair<String, String?> {
        val r = rels[id] ?: return id to null
        return (r.version ?: id) to r.record
    }

    /** The example path of the template, or why the node refuses it. */
    suspend fun askName() {
        val id = releaseIds.firstOrNull() ?: single
        if (id == null || tracks.isEmpty()) {
            example = ""
            exampleError = ""
            return
        }
        val (t, record) = target(id)
        val ask = NameAsk(t, record, if (zip) "" else template.text.trim(), if (zip) emptyList() else chosen(id), zip)
        when (val r = api.post<NameAnswer, NameAsk>("/api/name", ask)) {
            is ApiResult.Ok -> {
                example = r.value.example.orEmpty()
                exampleError = r.value.error?.let(::templateReason).orEmpty()
            }
            is ApiResult.Failure -> {
                example = ""
                exampleError = templateReason(r.message)
            }
        }
    }

    val canStart: Boolean
        get() = !busy && !loading && picked.isNotEmpty() && (to.isNotBlank() || group != null)

    /**
     * One `get` per release; true when every one started. The releases that started are unticked: Download again asks
     * only for the others.
     */
    suspend fun start(): Boolean {
        if (!canStart) return false
        error = ""
        busy = true
        try {
            return startAll()
        } finally {
            busy = false
        }
    }

    private suspend fun startAll(): Boolean {
        val ids = releaseIds
        val failed = mutableListOf<String>()
        val went = mutableListOf<String>()
        for (id in ids) {
            val rel = rels[id]
            val (t, record) = target(id)
            val ask = GetAsk(
                target = t,
                record = record,
                // A group's download goes to the group's folder: the node takes no `to` for it.
                to = if (rel?.groupId != null) null else to.trim(),
                zip = zip,
                applyCorrections = fixes.isNotEmpty() && corrections,
                tracks = if (zip) null else chosen(id),
                name = if (zip) null else template.text.trim(),
                extras = if (zip) null else extrasValue(),
                embedCover = if (zip) null else embed,
            )
            val r = api.post<JsonObject, GetAsk>("/api/get", ask)
            if (r is ApiResult.Failure) {
                failed += (if (ids.size > 1 && rel != null) "${rel.title}: " else "") + r.message
            } else {
                went += id
            }
        }
        error = failed.joinToString("\n")
        if (failed.isNotEmpty()) picked.filter { it.release in went }.forEach { checked[it.key] = false }
        return failed.isEmpty()
    }

    /** Every release asked for started, and the page has not gone back yet ([leftPage]). */
    var started by mutableStateOf(false)
        private set

    /** [start] in the view model's scope, which a rotation does not cut short (the screen's does). */
    fun startHere() {
        if (busy) return
        viewModelScope.launch { if (start()) started = true }
    }

    fun leftPage() {
        started = false
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class, FlowPreview::class)
@Composable
fun DownloadPageScreen(nav: Navigator, single: String?, asked: List<Route.DownloadTracks.Pick>) {
    val services = LocalAppServices.current
    val context = LocalContext.current
    val vm: DownloadPageVm = viewModel(key = "dl-page:$single:${asked.hashCode()}") {
        DownloadPageVm(services.api, single, asked)
    }
    // Every release started (in the view model): back to where the page was opened from.
    if (vm.started) {
        LaunchedEffect(Unit) {
            vm.leftPage()
            nav.back()
        }
    }

    // The example follows the form, 250 ms after it settles.
    LaunchedEffect(vm) {
        snapshotFlow { listOf(vm.template.text, vm.zip, vm.picked.map { it.key }, vm.loading) }
            .debounce(250)
            .collect { vm.askName() }
    }

    // The download's own folder, granted (docs/android/storage.md): its path goes in the download request.
    // The node is kept running while the picker is open: back from it, Download needs it at once.
    var choosing by rememberSaveable { mutableStateOf(false) }
    if (choosing) HoldNode("choose-folder")
    val picker = rememberLauncherForActivityResult(Pickers.folder) { uri: Uri? ->
        choosing = false
        if (uri != null) {
            services.folders.accept(uri).onSuccess { vm.to = it.path }.onFailure { vm.error = it.message.orEmpty() }
        }
    }

    val r = vm.release
    val title = when {
        vm.multi -> stringResource(R.string.dl_page_title, pluralStringResource(R.plurals.dl_tracks, vm.tracks.size, vm.tracks.size))
        r != null -> stringResource(R.string.dl_page_title, r.title.orEmpty())
        else -> stringResource(R.string.dl_page_loading)
    }
    val sub = when {
        vm.multi -> vm.rels.values.mapNotNull { it.title }.joinToString(" · ")
        r != null -> listOf(
            r.artist.orEmpty(),
            kindText(r.kind),
            r.format?.let { "FLAC $it" }.orEmpty(),
            DlFormat.size(r.size),
        ).filter { it.isNotBlank() }.joinToString(" · ")
        else -> ""
    }
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = { nav.back() }) {
                        Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.dl_close))
                    }
                },
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        if (r != null) {
                            Cover(r.thumb, r.title.orEmpty(), 40.dp)
                            Spacer(Modifier.width(12.dp))
                        }
                        Column {
                            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (sub.isNotEmpty()) {
                                Text(
                                    sub,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                },
            )
        },
        bottomBar = {
            Surface(tonalElevation = 3.dp) {
                Column(Modifier.navigationBarsPadding()) {
                    if (vm.error.isNotBlank()) {
                        Text(
                            vm.error,
                            color = MaterialTheme.colorScheme.error,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp).testTag("dl-page-error"),
                        )
                    }
                    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            stringResource(
                                R.string.dl_footer,
                                pluralStringResource(R.plurals.dl_tracks, vm.picked.size, vm.picked.size),
                                DlFormat.size(vm.bytes),
                            ),
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(onClick = { nav.back() }) { Text(stringResource(R.string.dl_cancel)) }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = vm::startHere,
                            enabled = vm.canStart,
                            modifier = Modifier.testTag("dl-page-download"),
                        ) {
                            Icon(Icons.Filled.Download, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.dl_download))
                        }
                    }
                }
            }
        },
    ) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding).testTag("dl-page")) {
            item {
                Form(vm, onChoose = {
                    choosing = true
                    // At the folder chosen, else Music (the app's own folder is not on shared storage).
                    picker.launch(services.folders.initialUri(vm.to) ?: services.folders.initialUri(PickedImports.primary(context) + "/Music"))
                })
            }
            item {
                val all = when {
                    vm.picked.isEmpty() -> ToggleableState.Off
                    vm.picked.size == vm.tracks.size -> ToggleableState.On
                    else -> ToggleableState.Indeterminate
                }
                HorizontalDivider()
                ListItem(
                    modifier = Modifier.clickable(enabled = !vm.zip) { vm.checkAll(all != ToggleableState.On) },
                    leadingContent = {
                        TriStateCheckbox(state = all, onClick = { vm.checkAll(all != ToggleableState.On) }, enabled = !vm.zip)
                    },
                    headlineContent = { Text(stringResource(R.string.dl_all_tracks)) },
                )
                HorizontalDivider()
            }
            items(vm.tracks, key = { it.key }) { t ->
                val discs = vm.rels[t.release]?.discs?.size ?: 1
                val on = vm.checked[t.key] == true
                ListItem(
                    modifier = Modifier.clickable(enabled = !vm.zip) { vm.checked[t.key] = !on }.testTag("dl-page-track"),
                    leadingContent = {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(checked = on, onCheckedChange = { vm.checked[t.key] = it }, enabled = !vm.zip)
                            if (!vm.multi) {
                                Text(
                                    DlFormat.trackNo(t.track.disc, t.track.n, discs),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.width(36.dp),
                                )
                            }
                        }
                    },
                    headlineContent = { Text(t.track.title.orEmpty(), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    supportingContent = {
                        val rel = vm.rels[t.release]
                        val line = listOfNotNull(
                            t.track.artist?.takeIf { it.isNotBlank() && it != rel?.artist },
                            rel?.title?.takeIf { vm.multi },
                        ).joinToString(" · ")
                        if (line.isNotEmpty()) Text(line, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    },
                    trailingContent = {
                        Column(horizontalAlignment = Alignment.End) {
                            Text(DlFormat.length(t.track.seconds), style = MaterialTheme.typography.bodySmall)
                            Text(DlFormat.size(t.track.size), style = MaterialTheme.typography.bodySmall)
                        }
                    },
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun Form(vm: DownloadPageVm, onChoose: () -> Unit) {
    val nav = io.github.defvs.sazanami.nav.LocalNavigator.current
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        // Save to
        val group = vm.group
        Label(stringResource(R.string.dl_save_to))
        Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                value = placeText(vm.to),
                onValueChange = {},
                readOnly = true,
                enabled = group == null,
                singleLine = true,
                placeholder = { Text(stringResource(R.string.dl_folder_hint)) },
                modifier = Modifier.weight(1f).testTag("dl-page-to"),
            )
            Spacer(Modifier.width(8.dp))
            OutlinedButton(onClick = onChoose, enabled = group == null) { Text(stringResource(R.string.dl_choose)) }
        }
        if (group != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Filled.Groups, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(
                    stringResource(R.string.dl_fact_shared_with) + " " + stringResource(R.string.dl_fact_shared_only, group.first),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        // Name template
        Label(stringResource(R.string.dl_template))
        OutlinedTextField(
            value = vm.template,
            onValueChange = { vm.template = it },
            enabled = !vm.zip,
            singleLine = true,
            placeholder = { Text(stringResource(R.string.dl_original_layout), fontFamily = FontFamily.Monospace) },
            textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
            modifier = Modifier.fillMaxWidth().testTag("dl-page-template"),
        )
        if (!vm.zip) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                TEMPLATE_NAMES.forEach { n ->
                    SuggestionChip(
                        onClick = { vm.insert(n) },
                        label = { Text(n, fontFamily = FontFamily.Monospace) },
                    )
                }
            }
        }

        // Example
        if (vm.example.isNotEmpty() || vm.exampleError.isNotEmpty()) {
            Label(stringResource(R.string.dl_example))
            if (vm.exampleError.isNotEmpty()) {
                Text(vm.exampleError, color = MaterialTheme.colorScheme.error, modifier = Modifier.testTag("dl-page-example-error"))
            } else {
                Text(
                    vm.example,
                    fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("dl-page-example"),
                )
            }
        }

        // Extras
        Label(stringResource(R.string.dl_extras))
        var open by remember { mutableStateOf(false) }
        ExposedDropdownMenuBox(expanded = open && !vm.zip, onExpandedChange = { if (!vm.zip) open = it }) {
            OutlinedTextField(
                value = extrasModeText(vm.extras),
                onValueChange = {},
                readOnly = true,
                enabled = !vm.zip,
                singleLine = true,
                trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = open) },
                modifier = Modifier.menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable).width(200.dp).testTag("dl-page-extras"),
            )
            ExposedDropdownMenu(expanded = open && !vm.zip, onDismissRequest = { open = false }) {
                ExtrasMode.entries.forEach { m ->
                    DropdownMenuItem(
                        text = { Text(extrasModeText(m)) },
                        onClick = {
                            vm.extras = m
                            open = false
                        },
                    )
                }
            }
        }
        if (vm.extras == ExtrasMode.Some && !vm.zip) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                vm.kindsHere.forEach { k ->
                    FilterChip(
                        selected = vm.kinds[k] == true,
                        onClick = { vm.kinds[k] = vm.kinds[k] != true },
                        label = { Text(roleText(k)) },
                    )
                }
            }
        }

        CheckRow(stringResource(R.string.dl_embed_cover), vm.embed, enabled = !vm.zip) { vm.embed = it }

        if (vm.fixes.isNotEmpty()) {
            CheckRow(stringResource(R.string.dl_apply_corrections), vm.corrections) { vm.corrections = it }
            OutlinedCard(Modifier.fillMaxWidth()) {
                vm.fixes.forEach { f ->
                    val alpha = if (vm.corrections) 1f else 0.6f
                    ListItem(
                        headlineContent = {
                            Text(correctionField(f), color = MaterialTheme.colorScheme.onSurface.copy(alpha = alpha))
                        },
                        supportingContent = {
                            Text(stringResource(R.string.dl_corr_change, f.current.orEmpty(), f.suggested.orEmpty()))
                        },
                        trailingContent = {
                            val by = f.by
                            if (by != null) {
                                Text(
                                    by.name?.takeIf { it.isNotBlank() } ?: by.fp?.chunked(4)?.joinToString(" ")?.take(19)
                                        ?: by.key.orEmpty().take(16),
                                    color = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.clickable { by.key?.let { nav.navigate(Route.User(it)) } },
                                )
                            }
                        },
                    )
                }
            }
        }

        if (!vm.multi) {
            CheckRow(stringResource(R.string.dl_zip), vm.zip, tag = "dl-page-zip") { vm.chooseZip(it) }
        }
    }
}

@Composable
private fun correctionField(f: Correction): String {
    val names = mapOf(
        "TITLE" to stringResource(R.string.dl_field_title),
        "ARTIST" to stringResource(R.string.dl_field_artist),
        "ALBUM" to stringResource(R.string.dl_field_album),
        "ALBUMARTIST" to stringResource(R.string.dl_field_albumartist),
        "DATE" to stringResource(R.string.dl_field_date),
        "LABEL" to stringResource(R.string.dl_field_label),
        "CATALOGNUMBER" to stringResource(R.string.dl_field_catalog),
        "GENRE" to stringResource(R.string.dl_field_genre),
        "EVENT" to stringResource(R.string.dl_field_event),
    )
    val name = names[f.field] ?: f.field
    val t = f.track
    return if (t != null) stringResource(R.string.dl_corr_track, t.disc, t.n, name) else name.replaceFirstChar { it.uppercase() }
}

@Composable
private fun extrasModeText(m: ExtrasMode): String = stringResource(
    when (m) {
        ExtrasMode.Auto -> R.string.dl_extras_auto
        ExtrasMode.All -> R.string.dl_extras_all
        ExtrasMode.None -> R.string.dl_extras_none
        ExtrasMode.Some -> R.string.dl_extras_some
    },
)

@Composable
private fun Label(text: String) {
    Text(text, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
fun CheckRow(text: String, checked: Boolean, enabled: Boolean = true, tag: String? = null, onChange: (Boolean) -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled) { onChange(!checked) }
            .let { if (tag != null) it.testTag(tag) else it },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(checked = checked, onCheckedChange = onChange, enabled = enabled)
        Text(
            text,
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) 1f else 0.38f),
        )
    }
}
