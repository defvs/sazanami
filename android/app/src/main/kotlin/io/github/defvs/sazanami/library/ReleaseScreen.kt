package io.github.defvs.sazanami.library

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Draw
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.filled.Upload
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SecondaryTabRow
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.LocalCanPop
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/** The release page's tabs. */
enum class ReleaseTab { Tracks, Versions, Files, Notes }

/** A question before an action: its title and the word of its button. */
class Ask(val title: String, val confirm: String, val run: () -> Unit)

/** A release page's state: the page, a download of it under way, the tab, the tracks picked. */
class ReleaseModel(private val api: SznApi, val id: String, initial: ReleaseTab) : ViewModel() {
    var page by mutableStateOf<ReleasePage?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var job by mutableStateOf<Job?>(null)
        private set
    var tab by mutableStateOf(initial)
    val picks = TrackPicks()
    var busy by mutableStateOf(false)
    var noteError by mutableStateOf<String?>(null)

    /** Reads the page (again, in place). */
    suspend fun load() {
        when (val r = api.get<ReleasePage>("/api/release/" + releasePath(id))) {
            is ApiResult.Ok -> {
                if (r.value != page) page = r.value
                job = r.value.job
                error = null
            }
            is ApiResult.Failure -> error = r.message
        }
    }

    /** Follows the download under way every second; the page is read again when it ends. */
    suspend fun followJob() {
        while (true) {
            val j = job ?: return
            if (!j.live) return
            delay(1_000)
            val n = (api.get<Job>("/api/downloads/" + enc(j.id)) as? ApiResult.Ok)?.value ?: continue
            if (n.id != j.id) continue
            val was = j.phase
            job = n
            if (was != n.phase && !n.live) load()
        }
    }

    /** Adds a note on the release's record; true when it was added. */
    suspend fun addNote(kind: String, field: String, text: String): Boolean {
        val p = page ?: return false
        val record = p.record ?: return false
        val body = buildJsonObject {
            put("target", record)
            put("kind", kind)
            if (kind == "metadata") putJsonObject("fields") { put(field, text) } else if (text.isNotEmpty()) put("text", text)
            p.group?.let { put("group", it.id) }
        }
        return send("/api/note", body)
    }

    /** Retracts a note of yours (a group's note as its author, the node's identity in the group). */
    suspend fun retract(n: Note): Boolean {
        val body = buildJsonObject {
            put("entry", n.id)
            if (n.group != null && n.author?.key?.isNotEmpty() == true) put("as", n.author.key)
        }
        return send("/api/retract", body)
    }

    /** Shares the release's folder with everyone (its groups kept), or stops sharing it with anyone. */
    suspend fun setShared(on: Boolean, hasGroups: Boolean): String? {
        val f = page?.folder ?: return null
        val body = buildJsonObject {
            put("path", f.path)
            put("shared", on)
            put("scan", false)
            if (!on && hasGroups) put("groups", JsonArray(emptyList()))
        }
        return change(body)
    }

    /** Shares the release's folder with a group too. */
    suspend fun shareWithGroup(group: String): String? {
        val f = page?.folder ?: return null
        val ids = f.groups.map { it.id }.let { if (group in it) it else it + group }
        val body = buildJsonObject {
            put("path", f.path)
            put("shared", f.shared)
            put("groups", JsonArray(ids.map { JsonPrimitive(it) }))
            put("scan", false)
        }
        return change(body)
    }

    private suspend fun change(body: JsonObject): String? =
        when (val r = api.post<JsonObject, JsonObject>("/api/library/add", body)) {
            is ApiResult.Ok -> {
                load()
                LibState.touch()
                null
            }
            is ApiResult.Failure -> r.message
        }

    private suspend fun send(path: String, body: JsonObject): Boolean {
        busy = true
        noteError = null
        val r = api.post<JsonObject, JsonObject>(path, body)
        busy = false
        return when (r) {
            is ApiResult.Ok -> {
                load()
                true
            }
            is ApiResult.Failure -> {
                noteError = r.message
                false
            }
        }
    }
}

/**
 * A release's page: cover, facts, who signed it and where it is here; what can be done (sign, download, edit,
 * share, play); its tracks, versions, files and notes; the releases it is also on and more by its artist.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReleaseScreen(nav: Navigator, id: String, initial: ReleaseTab) {
    val services = LocalAppServices.current
    val model = viewModel { ReleaseModel(services.api, id, initial) }
    val snackbar = remember { SnackbarHostState() }
    val actions = rememberLibActions(nav, snackbar)
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val status by LibState.status.collectAsStateWithLifecycle()
    val now by nowPlaying()
    var ask by remember { mutableStateOf<Ask?>(null) }
    var shareSheet by remember { mutableStateOf(false) }
    var trackMenu by remember { mutableStateOf<LibMenu?>(null) }
    var retracting by remember { mutableStateOf<Note?>(null) }
    val list = rememberLazyListState()
    val scrolled by remember { derivedStateOf { list.firstVisibleItemIndex > 0 } }
    val noteFocus = remember { FocusRequester() }

    LaunchedEffect(Unit) { model.load() }
    WatchLibrary { model.load() }
    val jobLive = model.job?.live == true
    LaunchedEffect(model.job?.id, jobLive) {
        if (jobLive) lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { model.followJob() }
    }
    BackHandler(enabled = model.picks.on) { model.picks.end() }

    val p = model.page
    val joined = status.groups.filter { it.state == "joined" }
    val hasGroups = joined.isNotEmpty()
    fun failed(m: String?) {
        if (m != null) actions.say(m)
    }

    Scaffold(
        topBar = {
            if (model.picks.on && p != null) {
                PickTracksBar(model, p, actions)
            } else {
                TopAppBar(
                    navigationIcon = {
                        if (LocalCanPop.current) {
                            IconButton(onClick = { nav.back() }) {
                                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                            }
                        }
                    },
                    title = {
                        if (p != null && scrolled) {
                            Text(p.title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    },
                    actions = {
                        if (p != null) {
                            ReleaseMore(
                                p, model.job, actions,
                                onNote = {
                                    model.tab = ReleaseTab.Notes
                                    scope.launch {
                                        list.animateScrollToItem(TABS_ITEM)
                                        runCatching { noteFocus.requestFocus() }
                                    }
                                },
                                onStopSharing = { path ->
                                    ask = Ask(
                                        actions.context.getString(R.string.lib_stop_sharing_q, path),
                                        actions.context.getString(R.string.lib_stop_sharing),
                                    ) { scope.launch { failed(model.setShared(false, hasGroups)) } }
                                },
                            )
                        }
                    },
                )
            }
        },
        bottomBar = {
            if (p != null && model.tab == ReleaseTab.Notes && p.record != null && !model.picks.on) {
                NoteComposer(model, p, noteFocus)
            }
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        when {
            p == null && model.error != null -> ListMessage(model.error.orEmpty(), Modifier.padding(padding), error = true)
            p == null -> Column(
                Modifier.padding(padding).fillMaxSize(),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) { CircularProgressIndicator() }
            else -> BoxWithConstraints(Modifier.padding(padding).fillMaxSize()) {
                val wide = maxWidth >= 600.dp
                val tracks = remember(p) { p.allTracks }
                LazyColumn(state = list, modifier = Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
                    // Read again, the page failed (the release gone, the node restarting): said above it.
                    model.error?.let { e -> item(key = "error") { ListMessage(e, error = true) } }
                    item(key = "head") {
                        ReleaseHead(p, wide, actions, mainGroups = joined)
                    }
                    item(key = "job") {
                        val j = model.job
                        if (j != null && j.live) JobBar(j) { nav.navigate(Route.DownloadJob(j.id)) }
                    }
                    item(key = "buttons") {
                        ReleaseButtons(
                            p, model.job, now, tracks, actions, hasGroups,
                            onShare = {
                                val path = p.folder?.path ?: return@ReleaseButtons
                                if (hasGroups) {
                                    shareSheet = true
                                } else {
                                    ask = Ask(
                                        actions.context.getString(R.string.lib_share_q, LibFmt.folderName(path)),
                                        actions.context.getString(R.string.lib_share),
                                    ) { scope.launch { failed(model.setShared(true, hasGroups)) } }
                                }
                            },
                            onShareGroup = { g ->
                                val path = p.folder?.path ?: return@ReleaseButtons
                                ask = Ask(
                                    actions.context.getString(R.string.lib_share_with_q, LibFmt.folderName(path), g.name ?: ""),
                                    actions.context.getString(R.string.lib_share),
                                ) { scope.launch { failed(model.shareWithGroup(g.id)) } }
                            },
                        )
                    }
                    item(key = "tabs") { ReleaseTabs(model, p) }
                    when (model.tab) {
                        ReleaseTab.Tracks -> trackItems(p, tracks, model, actions, now) { t -> trackMenu = LibMenu.ForTrack(t, tracks, p) }
                        ReleaseTab.Versions -> versionItems(p, hasGroups || p.group != null, actions)
                        ReleaseTab.Files -> fileItems(p, nav)
                        ReleaseTab.Notes -> noteItems(p, actions) { retracting = it }
                    }
                    if (p.alsoOn.isNotEmpty()) {
                        item(key = "also") {
                            SectionHeader(stringResource(R.string.lib_also_on), null, null)
                            TileRow(p.alsoOn, actions) { trackMenu = LibMenu.ForRelease(it) }
                        }
                    }
                    if (p.moreBy.isNotEmpty()) {
                        item(key = "more") {
                            val who = p.credits.firstOrNull() ?: p.artist
                            SectionHeader(
                                stringResource(R.string.lib_more_by, who),
                                null,
                                if (who.isNotEmpty()) ({ actions.openArtist(who) }) else null,
                            )
                            TileRow(p.moreBy, actions) { trackMenu = LibMenu.ForRelease(it) }
                        }
                    }
                }
            }
        }
    }

    if (shareSheet && p != null) {
        ShareSheet(p, joined, onDismiss = { shareSheet = false }, onEveryone = {
            val path = p.folder?.path.orEmpty()
            ask = Ask(
                actions.context.getString(R.string.lib_share_everyone_q, LibFmt.folderName(path)),
                actions.context.getString(R.string.lib_share),
            ) { scope.launch { failed(model.setShared(true, hasGroups)) } }
        }, onGroup = { g -> scope.launch { failed(model.shareWithGroup(g.id)) } })
    }
    ask?.let { a ->
        AlertDialog(
            onDismissRequest = { ask = null },
            title = { Text(a.title) },
            confirmButton = {
                TextButton(onClick = {
                    ask = null
                    a.run()
                }) { Text(a.confirm) }
            },
            dismissButton = { TextButton(onClick = { ask = null }) { Text(stringResource(R.string.lib_cancel)) } },
        )
    }
    retracting?.let { n ->
        AlertDialog(
            onDismissRequest = { retracting = null },
            title = { Text(stringResource(R.string.lib_retract_q)) },
            confirmButton = {
                TextButton(onClick = {
                    retracting = null
                    scope.launch { if (!model.retract(n)) failed(model.noteError) }
                }) { Text(stringResource(R.string.lib_retract)) }
            },
            dismissButton = { TextButton(onClick = { retracting = null }) { Text(stringResource(R.string.lib_cancel)) } },
        )
    }
    trackMenu?.let { LibMenuSheet(it, actions) { trackMenu = null } }
}

/** The index of the tabs in the page's list (Add a note… scrolls to them). */
private const val TABS_ITEM = 3

// ---- Head ---------------------------------------------------------------------------------------------------------------

@Composable
private fun ReleaseHead(p: ReleasePage, wide: Boolean, actions: LibActions, mainGroups: List<GroupSummary>) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Cover(p.thumb, p.title, p.cls, p.groups, Modifier.width(if (wide) 200.dp else 132.dp), markSize = 26.dp)
            Column(Modifier.weight(1f)) {
                Text(
                    p.title,
                    style = if (wide) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(creditText(p.artist, p.credits, actions::openArtist), style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.height(4.dp))
                val fmt = LibFmt.format(p.bits, p.rate)
                Text(
                    listOf(
                        kindWord(p.kind), p.store?.store.orEmpty(), p.date.orEmpty(),
                        trackFacts(p.discs.size, p.tracks, p.seconds),
                        if (fmt.isNotEmpty()) stringResource(R.string.lib_flac, fmt) else "",
                    ).filter { it.isNotEmpty() }.joinToString(" · "),
                    style = MaterialTheme.typography.bodyMedium,
                    color = muted,
                )
            }
        }
        Spacer(Modifier.height(10.dp))
        val label = listOfNotNull(p.label, p.catalog, p.event).filter { it.isNotBlank() }.joinToString(" · ")
        if (label.isNotEmpty()) Text(label, style = MaterialTheme.typography.bodyMedium, color = muted)
        Text(signedLine(p, actions), style = MaterialTheme.typography.bodyMedium, color = muted)
        p.path?.let { path ->
            Text(
                LibFmt.path(path) + pathSuffix(p),
                style = MaterialTheme.typography.bodyMedium,
                color = muted,
                maxLines = 2,
                overflow = TextOverflow.MiddleEllipsis,
            )
            val warn = unreachable(p, mainGroups)
            if (warn.isNotEmpty()) WarnBox(warn, Modifier.padding(top = 8.dp).fillMaxWidth())
        }
    }
}

/** "Signed by <name> for <group> · 2026-11-30 · 2 records · Log 100 % · AccurateRip", or "Not signed". */
@Composable
private fun signedLine(p: ReleasePage, actions: LibActions): AnnotatedString {
    val s = p.signer ?: return AnnotatedString(stringResource(R.string.lib_not_signed))
    val link = linkStyles()
    val by = stringResource(R.string.lib_signed_by)
    val forGroup = p.group?.let { stringResource(R.string.lib_for_group, it.name ?: stringResource(R.string.lib_a_group)) }
    val records = if (p.records > 1) pluralStringResource(R.plurals.lib_records, p.records, LibFmt.count(p.records.toLong())) else ""
    val cd = p.kind == "cd"
    val log = p.log?.score?.takeIf { cd }?.let { stringResource(R.string.lib_log_score, it) }.orEmpty()
    val ar = if (cd && p.log?.accuraterip == true) stringResource(R.string.lib_accuraterip) else ""
    val rest = listOf(LibFmt.day(p.signedMs), records, log, ar).filter { it.isNotEmpty() }
    return buildAnnotatedString {
        append(by)
        append(" ")
        appendLink(LibFmt.userName(s), "user:" + s.key, link) { actions.openUser(s.key) }
        forGroup?.let { append(" $it") }
        for (x in rest) append(" · $x")
    }
}

/** " · Shared with Everyone, Rooftop Club", " · Not shared", " · Shared"; nothing for a release no one signed. */
@Composable
private fun pathSuffix(p: ReleasePage): String {
    if (p.cls == "local") return ""
    val f = p.folder
    return when {
        f != null && f.groups.isNotEmpty() -> " · " + stringResource(R.string.lib_shared_with, sharedWith(f))
        p.cls == "unshared" || (f != null && !f.shared) -> " · " + stringResource(R.string.lib_not_shared)
        else -> " · " + stringResource(R.string.lib_shared)
    }
}

/** Who a folder is shared with: "Everyone, Rooftop Club", or "Nobody". */
@Composable
private fun sharedWith(f: Folder): String {
    val names = (if (f.shared) listOf(stringResource(R.string.lib_everyone)) else emptyList()) +
        f.groups.mapNotNull { it.name?.takeIf { n -> n.isNotBlank() } }
    return if (names.isEmpty()) stringResource(R.string.lib_nobody) else names.joinToString(", ")
}

/** For your own record: who cannot download it, no folder holding it here being shared with them; "" for none. */
@Composable
private fun unreachable(p: ReleasePage, groups: List<GroupSummary>): String {
    if (p.cls != "own") return ""
    val reach = p.reach ?: return ""
    val ids = reach.groups.map { it.id }
    val g = p.group
    if (g != null) {
        if (g.id in ids) return ""
        val name = g.name ?: groups.firstOrNull { it.id == g.id }?.name ?: stringResource(R.string.lib_a_group)
        return stringResource(R.string.lib_unreachable_group, name)
    }
    if (reach.public) return ""
    return stringResource(if (ids.isNotEmpty()) R.string.lib_unreachable_everyone else R.string.lib_unreachable)
}

/** A download of it under way: its bar, how far, Downloads. */
@Composable
private fun JobBar(j: Job, onDownloads: () -> Unit) {
    val rebuilding = j.phase == "rebuilding"
    val part = if (rebuilding) 1f else if (j.bytesTotal > 0) (j.bytesDone.toFloat() / j.bytesTotal).coerceIn(0f, 1f) else 0f
    val pct = LibFmt.percent(part.toDouble())
    val how = waitingWord(j).ifEmpty { if (j.downRate > 0) LibFmt.speed(j.downRate) else "" }
    val text = when {
        rebuilding -> stringResource(R.string.lib_job_checking)
        j.phase == "paused" -> stringResource(R.string.lib_job_paused, pct)
        how.isNotEmpty() -> "$pct · $how"
        else -> pct
    }
    Column(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
        if (rebuilding) LinearProgressIndicator(Modifier.fillMaxWidth()) else LinearProgressIndicator(progress = { part }, modifier = Modifier.fillMaxWidth())
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(1f))
            TextButton(onClick = onDownloads) { Text(stringResource(R.string.lib_downloads)) }
        }
    }
}

// ---- Buttons and menus -------------------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ReleaseButtons(
    p: ReleasePage,
    job: Job?,
    now: NowPlaying?,
    tracks: List<TrackRow>,
    actions: LibActions,
    hasGroups: Boolean,
    onShare: () -> Unit,
    onShareGroup: (GroupRef) -> Unit,
) {
    val live = job?.live == true
    val thisOne = now != null && now.releaseId == p.id
    val playing = thisOne && now.playing
    val play: () -> Unit = { if (thisOne) actions.toggle() else actions.play(tracks, 0, p) }
    val playLabel = stringResource(if (playing) R.string.lib_pause else R.string.lib_play)
    val playIcon = if (playing) Icons.Filled.Pause else Icons.Filled.PlayArrow
    FlowRow(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // The first is what the release is for here: sign it, download it, or play it.
        when (p.cls) {
            "local" -> Main(stringResource(R.string.lib_sign), Icons.Filled.Draw, p.path != null) { actions.sign(p.path.orEmpty(), p.title) }
            "net" -> Main(stringResource(R.string.lib_download), Icons.Filled.Download, !live) { actions.download(p.id) }
            else -> Main(playLabel, playIcon, tracks.isNotEmpty(), play)
        }
        if (p.cls == "own") Second(stringResource(R.string.lib_edit), Icons.Filled.Edit, p.record != null) { actions.edit(p.record.orEmpty(), p.title) }
        if (p.cls == "unshared" && p.folder != null) {
            Second(stringResource(if (hasGroups) R.string.lib_share_folder else R.string.lib_share_folder_plain), Icons.Filled.Upload, true, onShare)
        }
        // Your record for a group, its folder not shared with the group: share it.
        val g = p.group
        if (p.cls == "own" && g != null && p.folder != null && p.reach != null && p.reach.groups.none { it.id == g.id }) {
            Second(stringResource(R.string.lib_share_folder_plain), Icons.Filled.Groups, true) { onShareGroup(g) }
        }
        if (p.cls == "local" || p.cls == "net") Second(playLabel, playIcon, tracks.isNotEmpty(), play)
    }
}

@Composable
private fun Main(label: String, icon: ImageVector, enabled: Boolean, onClick: () -> Unit) {
    Button(onClick = onClick, enabled = enabled) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(label)
    }
}

@Composable
private fun Second(label: String, icon: ImageVector, enabled: Boolean, onClick: () -> Unit) {
    OutlinedButton(onClick = onClick, enabled = enabled) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(label)
    }
}

/** The page's More: Copy record ID, Add a note…, Show in Downloads, Stop sharing folder. */
@Composable
private fun ReleaseMore(
    p: ReleasePage,
    job: Job?,
    actions: LibActions,
    onNote: () -> Unit,
    onStopSharing: (String) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    IconButton(onClick = { open = true }) {
        Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.menu_more))
    }
    val f = p.folder
    DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
        val recordLabel = stringResource(R.string.lib_record_id)
        DropdownMenuItem(
            text = { Text(stringResource(R.string.lib_copy_record)) },
            enabled = p.record != null,
            onClick = {
                open = false
                actions.copy(recordLabel, p.record.orEmpty())
            },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.lib_add_note)) },
            enabled = p.record != null,
            onClick = {
                open = false
                onNote()
            },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.lib_show_in_downloads)) },
            enabled = job != null,
            onClick = {
                open = false
                job?.let { actions.nav.navigate(Route.DownloadJob(it.id)) }
            },
        )
        val canStop = f != null && ((p.cls == "shared" && f.shared) || f.groups.isNotEmpty() || (p.cls == "own" && f.shared))
        if (f != null) {
            HorizontalDivider()
            DropdownMenuItem(
                text = { Text(stringResource(R.string.lib_stop_sharing_folder)) },
                enabled = canStop,
                onClick = {
                    open = false
                    onStopSharing(LibFmt.folderName(f.path))
                },
            )
        }
    }
}

/** Share folder…: with everyone, or with a group it is not shared with yet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ShareSheet(
    p: ReleasePage,
    joined: List<GroupSummary>,
    onDismiss: () -> Unit,
    onEveryone: () -> Unit,
    onGroup: (GroupSummary) -> Unit,
) {
    val f = p.folder ?: return
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 8.dp)) {
            Text(
                stringResource(R.string.lib_share_title, LibFmt.folderName(f.path)),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
            )
            val sheet = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow)
            ListItem(
                leadingContent = { Icon(Icons.Filled.Public, contentDescription = null) },
                headlineContent = { Text(stringResource(R.string.lib_with_everyone)) },
                colors = sheet,
                modifier = Modifier.combinedClickable(enabled = !f.shared, onClick = {
                    onDismiss()
                    onEveryone()
                }),
            )
            for (g in joined) {
                val already = f.groups.any { it.id == g.id }
                val color = if (already) MaterialTheme.colorScheme.onSurface.copy(alpha = 0.38f) else MaterialTheme.colorScheme.onSurface
                ListItem(
                    leadingContent = { Icon(Icons.Filled.Groups, contentDescription = null, tint = color) },
                    headlineContent = { Text(stringResource(R.string.lib_with_group, g.name), color = color) },
                    colors = sheet,
                    modifier = Modifier.combinedClickable(enabled = !already, onClick = {
                        onDismiss()
                        onGroup(g)
                    }),
                )
            }
        }
    }
}

/** Picking tracks of a release on the network: Cancel, All, Play, Download N tracks… */
@Composable
private fun PickTracksBar(model: ReleaseModel, p: ReleasePage, actions: LibActions) {
    val tracks = remember(p) { p.allTracks }
    val picks = model.picks
    TracksPickBar(
        picked = picks.size,
        pickable = tracks.count { !it.held },
        onAll = { picks.all(tracks, it) },
        onCancel = { picks.end() },
        onPlay = { actions.play(picks.inOrder(tracks), 0, p) },
        onDownload = {
            actions.downloadTracks(picks.inOrder(tracks))
            picks.end()
        },
    )
}

// ---- Tabs ---------------------------------------------------------------------------------------------------------------

@Composable
private fun ReleaseTabs(model: ReleaseModel, p: ReleasePage) {
    val tabs = listOf(
        ReleaseTab.Tracks to true,
        ReleaseTab.Versions to p.versions.isNotEmpty(),
        ReleaseTab.Files to p.files.isNotEmpty(),
        ReleaseTab.Notes to (p.record != null),
    )
    // A tab with nothing in it is not chosen (a release here no one signed has no versions and no notes).
    LaunchedEffect(p) {
        if (tabs.none { it.first == model.tab && it.second }) model.tab = ReleaseTab.Tracks
    }
    SecondaryTabRow(selectedTabIndex = model.tab.ordinal) {
        for ((t, enabled) in tabs) {
            Tab(
                selected = model.tab == t,
                enabled = enabled,
                onClick = { model.tab = t },
                text = {
                    Text(
                        stringResource(
                            when (t) {
                                ReleaseTab.Tracks -> R.string.lib_tracks
                                ReleaseTab.Versions -> R.string.lib_versions
                                ReleaseTab.Files -> R.string.lib_files
                                ReleaseTab.Notes -> R.string.lib_notes
                            },
                        ),
                    )
                },
            )
        }
    }
}

private fun androidx.compose.foundation.lazy.LazyListScope.trackItems(
    p: ReleasePage,
    tracks: List<TrackRow>,
    model: ReleaseModel,
    actions: LibActions,
    now: NowPlaying?,
    onMenu: (TrackRow) -> Unit,
) {
    val multi = p.discs.size > 1
    val checkable = p.cls == "net"
    var at = 0
    for ((di, d) in p.discs.withIndex()) {
        if (multi) {
            item(key = "disc:$di") {
                val title = d.title?.takeIf { it.isNotBlank() }
                Text(
                    stringResource(R.string.lib_disc, d.n) + (title?.let { " · $it" } ?: ""),
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(start = 16.dp, top = 16.dp, bottom = 4.dp),
                )
            }
        }
        val start = at
        val list = tracks.subList(start, start + d.tracks.size)
        at += d.tracks.size
        itemsIndexed(list, key = { i, t -> "t:$di:$i:${t.pcmId}" }) { i, t ->
            val picks = model.picks
            TrackItem(
                t,
                onClick = { if (picks.on) picks.toggle(t) else actions.play(tracks, start + i, p) },
                onLongClick = {
                    when {
                        picks.on -> picks.toggle(t)
                        checkable -> picks.start(t)
                        else -> onMenu(t)
                    }
                },
                onArtist = actions::openArtist,
                onRelease = {},
                number = t.n.toString(),
                showArtist = t.artist.isNotEmpty() && t.artist != p.artist,
                picked = if (picks.on) t in picks else null,
                playing = now != null && now.releaseId == p.id && now.pcmId == t.pcmId,
            )
        }
    }
}

private fun androidx.compose.foundation.lazy.LazyListScope.versionItems(p: ReleasePage, showFor: Boolean, actions: LibActions) {
    items(p.versions, key = { "v:" + (it.record ?: it.version ?: it.hashCode().toString()) }) { v ->
        val signer = v.signer
        val line1 = listOf(
            LibFmt.day(v.signedMs),
            if (!showFor || signer == null) "" else v.group?.let { stringResource(R.string.lib_for_group, it.name.orEmpty()) }
                ?: stringResource(R.string.lib_for_everyone),
            kindWord(v.kind),
        ).filter { it.isNotEmpty() }.joinToString(" · ")
        val line2 = listOf(
            v.log?.score?.let { stringResource(R.string.lib_log_score, it) }.orEmpty(),
            when (v.log?.accuraterip) {
                true -> stringResource(R.string.lib_ar_match)
                false -> stringResource(R.string.lib_ar_no_match)
                null -> ""
            },
        ).filter { it.isNotEmpty() }.joinToString(" · ")
        val audio = stringResource(
            when {
                v.current -> R.string.lib_version_shown
                v.version == p.version -> R.string.lib_version_same
                else -> R.string.lib_version_other
            },
        )
        ListItem(
            leadingContent = {
                if (signer != null) UserAvatar(signer, 40.dp) else Spacer(Modifier.size(40.dp))
            },
            headlineContent = {
                Text(if (signer != null) LibFmt.userName(signer) else stringResource(R.string.lib_not_signed), maxLines = 1, overflow = TextOverflow.Ellipsis)
            },
            supportingContent = if (line1.isEmpty() && line2.isEmpty()) {
                null
            } else {
                { Text(listOf(line1, line2).filter { it.isNotEmpty() }.joinToString("\n")) }
            },
            trailingContent = { Text(audio, style = MaterialTheme.typography.labelMedium) },
            colors = if (v.current) ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainer) else ListItemDefaults.colors(),
            modifier = Modifier.combinedClickable(enabled = !v.current, onClick = {
                // Another record of the same audio is this release seen through that record.
                if (v.version == p.version && v.record != null) actions.openRelease(p.id.substringBefore("?record="), v.record)
                else (v.id ?: v.version)?.let { actions.openRelease(it) }
            }),
        )
    }
}

internal fun androidx.compose.foundation.lazy.LazyListScope.fileItems(p: ReleasePage, nav: Navigator) {
    items(p.files, key = { "f:" + it.path }) { f ->
        val text = f.role in listOf("log", "cue", "playlist", "other") && f.blob != null
        ListItem(
            leadingContent = { Icon(fileIcon(f.role), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant) },
            headlineContent = { Text(f.path, maxLines = 2, overflow = TextOverflow.MiddleEllipsis) },
            supportingContent = { Text(roleWord(f.role) + " · " + LibFmt.size(f.size)) },
            modifier = Modifier.combinedClickable(enabled = text, onClick = { nav.navigate(Route.Text(f.blob.orEmpty(), f.path, release = p.id, path = f.path)) }),
        )
    }
}

private fun fileIcon(role: String): ImageVector = when (role) {
    "audio" -> Icons.Filled.AudioFile
    "log", "cue", "playlist", "tags" -> Icons.Filled.Description
    "cover", "scan", "booklet", "thumb" -> Icons.Filled.Image
    else -> Icons.AutoMirrored.Filled.InsertDriveFile
}

private fun androidx.compose.foundation.lazy.LazyListScope.noteItems(p: ReleasePage, actions: LibActions, onRetract: (Note) -> Unit) {
    if (p.notes.isEmpty()) {
        item(key = "no-notes") { ListMessage(stringResource(R.string.lib_no_notes)) }
    }
    items(p.notes, key = { "n:" + it.id }) { n ->
        val link = linkStyles()
        val kind = noteKindWord(n.kind)
        val fields = n.fields.map { (k, v) -> fieldWord(k) + ": " + v }
        val body = (fields + listOfNotNull(n.text?.takeIf { it.isNotBlank() })).joinToString(" · ")
        val head = buildAnnotatedString {
            append(kind)
            n.author?.let { a ->
                append(" · ")
                appendLink(LibFmt.userName(a), "user:" + a.key, link) { actions.openUser(a.key) }
            }
        }
        ListItem(
            headlineContent = { Text(head) },
            supportingContent = if (body.isEmpty()) null else ({ Text(body) }),
            trailingContent = { Text(LibFmt.day(n.ts), style = MaterialTheme.typography.labelMedium) },
            modifier = Modifier.combinedClickable(
                enabled = n.retractable,
                onClick = { onRetract(n) },
                onLongClick = { onRetract(n) },
            ),
        )
    }
    if (p.corrections.isNotEmpty()) {
        item(key = "corrections") {
            Text(
                stringResource(R.string.lib_corrections),
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(start = 16.dp, top = 16.dp, bottom = 4.dp),
            )
        }
        items(p.corrections.size, key = { "c:$it" }) { i ->
            val c = p.corrections[i]
            val multi = p.discs.size > 1
            val where = c.track?.let { t ->
                if (multi) stringResource(R.string.lib_field_on_disc_track, fieldWord(c.field), t.disc, t.n)
                else stringResource(R.string.lib_field_on_track, fieldWord(c.field), t.n)
            } ?: fieldWord(c.field)
            val by = c.by
            ListItem(
                headlineContent = { Text(where) },
                supportingContent = { Text((c.current ?: "") + " → " + (c.suggested ?: "")) },
                trailingContent = by?.let { u ->
                    {
                        val link = linkStyles()
                        Text(buildAnnotatedString { appendLink(LibFmt.userName(u), "user:" + u.key, link) { actions.openUser(u.key) } })
                    }
                },
            )
        }
    }
}

/** Add a note: its kind (and the field for metadata), the text, Add note. */
@Composable
private fun NoteComposer(model: ReleaseModel, p: ReleasePage, focus: FocusRequester) {
    var kind by rememberSaveable { mutableStateOf("comment") }
    var field by rememberSaveable { mutableStateOf("TITLE") }
    var text by rememberSaveable { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    val can = !model.busy && (text.isNotBlank() || kind == "preferred")
    fun add() {
        if (!can) return
        scope.launch { if (model.addNote(kind, field, text.trim())) text = "" }
    }
    Surface(tonalElevation = 3.dp, modifier = Modifier.imePadding()) {
        Column(Modifier.navigationBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Choice(noteKindWord(kind), listOf("comment", "metadata", "bad_rip", "preferred"), kind, { noteKindWord(it) }) { kind = it }
                if (kind == "metadata") {
                    Choice(fieldWord(field), NOTE_FIELDS.map { it.first }, field, { fieldWord(it) }) { field = it }
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val group = p.group
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    placeholder = {
                        Text(
                            when {
                                kind == "metadata" -> stringResource(R.string.lib_note_value)
                                group != null -> stringResource(R.string.lib_note_for, group.name.orEmpty())
                                else -> stringResource(R.string.lib_note_hint)
                            },
                        )
                    },
                    isError = model.noteError != null,
                    supportingText = model.noteError?.let { e -> { Text(e) } },
                    singleLine = true,
                    modifier = Modifier.weight(1f).focusRequester(focus),
                )
                FilledTonalButton(onClick = ::add, enabled = can) { Text(stringResource(R.string.lib_add_note_button)) }
            }
        }
    }
}

/** A small menu button choosing one of [values]. */
@Composable
private fun <T> Choice(label: String, values: List<T>, current: T, word: @Composable (T) -> String, onPick: (T) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Column {
        OutlinedButton(onClick = { open = true }, contentPadding = PaddingValues(start = 16.dp, end = 8.dp)) {
            Text(label)
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            for (v in values) {
                DropdownMenuItem(
                    text = { Text(word(v)) },
                    leadingIcon = { RadioButton(selected = v == current, onClick = null) },
                    onClick = {
                        open = false
                        onPick(v)
                    },
                )
            }
        }
    }
}

/** A row of release tiles (Also on, More by). */
@Composable
fun TileRow(list: List<ReleaseRow>, actions: LibActions, tile: Dp = 120.dp, onMenu: (ReleaseRow) -> Unit) {
    LazyRow(contentPadding = PaddingValues(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        items(list, key = { it.id }) { r ->
            ReleaseTile(r, { actions.openRelease(r.id) }, { onMenu(r) }, Modifier.width(tile))
        }
    }
}
