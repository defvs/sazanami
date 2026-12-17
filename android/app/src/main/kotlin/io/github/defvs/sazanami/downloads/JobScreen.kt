package io.github.defvs.sazanami.downloads

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.LocalCanPop
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/** Which transfer a [Route.DownloadJob] names: `d:<job>` or a bare job id, `o:<download>`, `u:<upload>`. */
sealed interface JobRef {
    data class Download(val id: String) : JobRef
    data class Orphan(val download: Long) : JobRef
    data class Upload(val id: String) : JobRef

    companion object {
        fun parse(s: String): JobRef = when {
            s.startsWith("d:") -> Download(s.removePrefix("d:"))
            s.startsWith("o:") -> Orphan(s.removePrefix("o:").toLongOrNull() ?: -1)
            s.startsWith("u:") -> Upload(s.removePrefix("u:"))
            else -> Download(s)
        }
    }
}

/** One transfer's details, refreshed while on screen. */
class JobVm(private val api: SznApi, val ref: JobRef) : ViewModel() {
    var row by mutableStateOf<TransferRow?>(null)
        private set
    var detail by mutableStateOf<JobDetail?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    /** The node no longer lists the job (a finished one leaves the list when the node restarts). */
    var gone by mutableStateOf(false)
        private set
    var thumb by mutableStateOf<String?>(null)
        private set
    private var thumbAsked = false

    suspend fun refresh() {
        when (ref) {
            is JobRef.Download -> when (val r = api.get<JsonObject>("/api/downloads/${ref.id}")) {
                is ApiResult.Ok -> {
                    val job = api.json.decodeFromJsonElement(Job.serializer(), r.value)
                    row = TransferRow.of(job)
                    detail = api.json.decodeFromJsonElement(JobDetail.serializer(), r.value)
                    error = null
                }
                is ApiResult.Failure -> {
                    error = r.message
                    gone = r is ApiResult.Refused && api.get<DownloadsAnswer>("/api/downloads").getOrNull()
                        ?.downloads?.none { it.id?.toString() == ref.id } == true
                }
            }
            is JobRef.Orphan -> when (val r = api.get<DownloadsAnswer>("/api/downloads")) {
                is ApiResult.Ok -> {
                    val job = r.value.downloads.firstOrNull { it.id == null && it.download == ref.download }
                    row = job?.let(TransferRow::of)
                    gone = job == null
                    error = null
                }
                is ApiResult.Failure -> error = r.message
            }
            is JobRef.Upload -> when (val r = api.get<UploadsAnswer>("/api/uploads")) {
                is ApiResult.Ok -> {
                    val u = r.value.uploads.firstOrNull { it.id == ref.id }
                    if (u != null) {
                        row = TransferRow.of(u)
                        detail = JobDetail(peers = u.peers)
                    }
                    gone = u == null
                    error = null
                }
                is ApiResult.Failure -> error = r.message
            }
        }
        val v = row?.release
        if (!thumbAsked && v != null) {
            thumbAsked = true
            thumb = api.get<ReleaseAnswer>("/api/release/$v").getOrNull()?.thumb
        }
    }

    suspend fun act(what: String): String? {
        val id = row?.job?.id ?: return null
        val r = api.post<JsonObject>("/api/downloads/$id/$what")
        refresh()
        return (r as? ApiResult.Failure)?.message
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun JobScreen(nav: Navigator, id: String) {
    val services = LocalAppServices.current
    val vm: JobVm = viewModel(key = "job:$id") { JobVm(services.api, JobRef.parse(id)) }
    val nodeState by services.node.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var tab by rememberSaveable { mutableIntStateOf(0) }
    var cancelling by remember { mutableStateOf(false) }
    PollWhileStarted(nodeState, 1_000) { vm.refresh() }

    val row = vm.row
    val failOpen = stringResource(R.string.dl_open_failed, "%s")
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    if (LocalCanPop.current) {
                        IconButton(onClick = { nav.back() }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    }
                },
                title = { Text(row?.let { rowName(it) }.orEmpty(), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                actions = {
                    if (row != null) {
                        if (row.canResume) {
                            IconButton(onClick = { scope.launch { vm.act("resume")?.let { snackbar.showSnackbar(it) } } }) {
                                Icon(Icons.Filled.PlayArrow, contentDescription = stringResource(R.string.dl_resume))
                            }
                        }
                        if (row.canPause) {
                            IconButton(onClick = { scope.launch { vm.act("pause")?.let { snackbar.showSnackbar(it) } } }) {
                                Icon(Icons.Filled.Pause, contentDescription = stringResource(R.string.dl_pause))
                            }
                        }
                        if (row.canCancel) {
                            IconButton(onClick = { cancelling = true }) {
                                Icon(
                                    Icons.Filled.Stop,
                                    contentDescription = stringResource(R.string.dl_cancel),
                                    tint = MaterialTheme.colorScheme.error,
                                )
                            }
                        }
                        val folder = row.openable
                        if (canOpen(services.folders, folder)) {
                            IconButton(onClick = {
                                if (folder != null && !openFolder(context, services.folders, folder)) {
                                    scope.launch { snackbar.showSnackbar(failOpen.replace("%s", folder)) }
                                }
                            }) {
                                Icon(Icons.Filled.Folder, contentDescription = stringResource(R.string.dl_open_folder))
                            }
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding)) {
            if (row == null) {
                val why = if (vm.gone) stringResource(R.string.dl_job_gone) else vm.error
                why?.let { Text(it, Modifier.padding(16.dp).testTag("job-gone"), color = MaterialTheme.colorScheme.onSurfaceVariant) }
                return@Column
            }
            JobHead(row, vm.thumb)
            val tabs = listOf(R.string.dl_tab_general, R.string.dl_tab_peers, R.string.dl_tab_files, R.string.dl_tab_pieces)
            PrimaryTabRow(selectedTabIndex = tab) {
                tabs.forEachIndexed { i, t ->
                    // An upload has no files or pieces of its own to show.
                    val enabled = !(row.isUpload && i >= 2) && !(row.isOrphan && i >= 1)
                    Tab(
                        selected = tab == i,
                        onClick = { tab = i },
                        enabled = enabled,
                        text = { Text(stringResource(t)) },
                        modifier = Modifier.testTag("job-tab-$i"),
                    )
                }
            }
            when (tab) {
                0 -> Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(vertical = 8.dp)) {
                    Facts(jobFacts(row, vm.detail, nav))
                }
                1 -> PeersTab(row, vm.detail, nav)
                2 -> FilesTab(vm.detail)
                else -> PiecesTab(row, vm.detail?.pieces)
            }
        }
    }

    if (cancelling && row != null) {
        AlertDialog(
            onDismissRequest = { cancelling = false },
            title = { Text(stringResource(R.string.dl_cancel_q, rowName(row))) },
            confirmButton = {
                TextButton(onClick = {
                    cancelling = false
                    scope.launch { vm.act("cancel")?.let { snackbar.showSnackbar(it) } }
                }) { Text(stringResource(R.string.dl_cancel_download)) }
            },
            dismissButton = { TextButton(onClick = { cancelling = false }) { Text(stringResource(R.string.dl_cancel)) } },
        )
    }
}

@Composable
private fun JobHead(row: TransferRow, thumb: String?) {
    Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
        Cover(thumb, row.title, 56.dp)
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            val parts = mutableListOf(stateText(row))
            if (row.isUpload) {
                if (row.state == "uploading") {
                    DlFormat.speed(row.up).takeIf { it.isNotEmpty() }?.let { parts += "↑ $it" }
                    parts += pluralStringResource(R.plurals.dl_peers, row.peers, row.peers)
                }
            } else if (row.state == "running") {
                DlFormat.speed(row.down).takeIf { it.isNotEmpty() }?.let { parts += "↓ $it" }
                DlFormat.speed(row.up).takeIf { it.isNotEmpty() }?.let { parts += "↑ $it" }
                parts += pluralStringResource(R.plurals.dl_peers, row.peers, row.peers)
                if (row.down > 0) parts += DlFormat.eta(row.eta)
            }
            Text(
                parts.joinToString(" · "),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            val frac = row.fraction
            if (frac != null) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 8.dp)) {
                    LinearProgressIndicator(
                        progress = { frac.toFloat() },
                        modifier = Modifier.weight(1f).height(6.dp),
                        color = barColor(row.state),
                        drawStopIndicator = {},
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(DlFormat.percent(frac), style = MaterialTheme.typography.labelMedium)
                }
            }
        }
    }
}

/** The General tab's facts, in the desktop's order. */
@Composable
private fun jobFacts(row: TransferRow, detail: JobDetail?, nav: Navigator): List<Fact> {
    val out = mutableListOf<Fact>()
    val u = row.upload
    if (u != null) {
        val rel = u.release
        out += Fact(
            stringResource(R.string.dl_fact_release),
            rel?.title.orEmpty(),
            onClick = row.release?.let { v -> { nav.navigate(Route.Release(v)) } },
        )
        rel?.artist?.takeIf { it.isNotBlank() }?.let { out += Fact(stringResource(R.string.dl_fact_artist), it) }
        if (u.what == "tracks") out += Fact(stringResource(R.string.dl_fact_tracks), (u.tracks ?: 0).toString())
        u.files?.takeIf { it > 0 }?.let { out += Fact(stringResource(R.string.dl_fact_files), it.toString()) }
        u.size?.let { out += Fact(stringResource(R.string.dl_fact_size), DlFormat.size(it)) }
        out += Fact(stringResource(R.string.dl_fact_uploaded), DlFormat.size(u.sent))
        if (u.state == "uploading") {
            out += Fact(
                stringResource(R.string.dl_fact_speed),
                DlFormat.speed(u.upRate).ifEmpty { stringResource(R.string.dl_zero_rate) },
            )
            out += Fact(stringResource(R.string.dl_fact_peers), u.peers.size.toString())
        }
        out += Fact(stringResource(R.string.dl_fact_started), DlFormat.stamp(u.startedMs))
        if (u.state != "uploading") out += Fact(stringResource(R.string.dl_fact_last), DlFormat.stamp(u.lastMs))
        return out
    }
    val j = row.job ?: return out
    val frac = row.fraction ?: 0.0
    if (row.isOrphan) {
        out += Fact(stringResource(R.string.dl_fact_done), DlFormat.size(j.bytesDone) + " · " + DlFormat.percent(frac))
        return out
    }
    val files = detail?.files
    val fileCount = files?.size ?: ((j.trackCount ?: 0) + ((j.fileCount as? kotlinx.serialization.json.JsonPrimitive)
        ?.content?.toIntOrNull() ?: 0))
    out += Fact(
        stringResource(R.string.dl_fact_release),
        j.title.orEmpty(),
        onClick = row.release?.let { v -> { nav.navigate(Route.Release(v)) } },
    )
    // Until it is written, the folder the files go to.
    val top = files?.map { it.path }?.let(::commonTop).orEmpty()
    val into = if (j.output.isNullOrBlank() && !j.zip && !j.outDir.isNullOrBlank() && top.isNotEmpty()) {
        j.outDir.trimEnd('/') + "/" + top
    } else {
        ""
    }
    out += Fact(stringResource(R.string.dl_fact_saved_to), placeText(j.output?.takeIf { it.isNotBlank() } ?: into.ifEmpty { j.outDir.orEmpty() }))
    j.groupName?.let { out += Fact(stringResource(R.string.dl_fact_shared_with), stringResource(R.string.dl_fact_shared_only, it)) }
    val size = j.size ?: j.bytesTotal
    out += Fact(
        stringResource(R.string.dl_fact_size),
        stringResource(R.string.dl_fact_size_files, DlFormat.size(size), pluralStringResource(R.plurals.dl_files, fileCount, fileCount)),
    )
    out += Fact(
        stringResource(R.string.dl_fact_done),
        DlFormat.size(Math.round(frac * size)) + " · " + DlFormat.percent(frac),
    )
    // A download that found every file already here fetched no pieces: no "0 × 1 MiB" line.
    detail?.pieces?.takeIf { it.total > 0 }?.let { p ->
        out += Fact(
            stringResource(R.string.dl_fact_pieces),
            stringResource(R.string.dl_fact_pieces_value, DlFormat.count(p.total), DlFormat.pieceSize(p.size), DlFormat.count(p.held)),
        )
    }
    out += Fact(stringResource(R.string.dl_fact_uploaded), DlFormat.size(j.uploaded))
    out += Fact(stringResource(R.string.dl_fact_added), DlFormat.stamp(j.startedMs ?: j.addedMs))
    if (j.state == "done" && j.finishedMs != null) {
        out += Fact(stringResource(R.string.dl_fact_completed), DlFormat.stamp(j.finishedMs))
    }
    out += Fact(stringResource(R.string.dl_fact_template), j.name?.takeIf { it.isNotBlank() } ?: stringResource(R.string.dl_original_layout))
    out += Fact(stringResource(R.string.dl_fact_extras), extrasText(j.extras))
    if (j.embedCover) out += Fact(stringResource(R.string.dl_fact_cover), stringResource(R.string.dl_fact_cover_embedded))
    if (j.zip) out += Fact(stringResource(R.string.dl_fact_zip), stringResource(R.string.dl_fact_zip_value))
    j.error?.takeIf { it.isNotBlank() }?.let { out += Fact(stringResource(R.string.dl_fact_error), it, Fact.Tone.Error) }
    if (j.missing.isNotEmpty()) out += Fact(stringResource(R.string.dl_fact_missing), j.missing.joinToString(", "), Fact.Tone.Warning)
    return out
}

/** The folder every path is in ("A/x", "A/y" → "A"), or "". */
fun commonTop(paths: List<String>): String {
    if (paths.isEmpty()) return ""
    val tops = paths.map { p -> p.indexOf('/').let { if (it > 0) p.substring(0, it) else "" } }
    return if (tops.all { it == tops[0] }) tops[0] else ""
}

/** A folder as the user knows it: shared storage without its volume, the app's own folder as "Inside the app". */
@Composable
fun placeText(path: String): String {
    if (path.isBlank()) return ""
    if (path.startsWith("/data/")) {
        val rest = path.substringAfter("/node/downloads", "")
        return stringResource(R.string.dl_in_app) + rest
    }
    return DlFormat.place(path)
}

@Composable
private fun PeersTab(row: TransferRow, detail: JobDetail?, nav: Navigator) {
    val active = if (row.isUpload) row.state == "uploading" else row.state == "running"
    if (detail != null && detail.peers.isEmpty()) {
        EmptyLine(if (nothingFetched(row, detail.pieces)) R.string.dl_nothing_fetched else R.string.dl_no_peers)
        return
    }
    LazyColumn(Modifier.fillMaxSize().testTag("job-peers")) {
        items(detail?.peers.orEmpty(), key = { it.peer }) { p ->
            val who = p.name?.takeIf { it.isNotBlank() }
                ?: p.key?.takeIf { it.isNotBlank() }?.let { if (it.length > 24) it.take(24) + "…" else it }
                ?: stringResource(R.string.dl_unknown_key)
            val rates = listOfNotNull(
                DlFormat.speed(if (active && !row.isUpload) p.downRate else 0.0).takeIf { it.isNotEmpty() }?.let { "↓ $it" },
                DlFormat.speed(if (active) p.upRate else 0.0).takeIf { it.isNotEmpty() }?.let { "↑ $it" },
            ).joinToString(" · ")
            ListItem(
                headlineContent = {
                    Text(
                        who,
                        color = if (p.key.isNullOrBlank()) Color.Unspecified else MaterialTheme.colorScheme.primary,
                        modifier = if (p.key.isNullOrBlank()) Modifier else Modifier.clickable { nav.navigate(Route.User(p.key)) },
                    )
                },
                supportingContent = {
                    Column {
                        p.address?.takeIf { it.isNotBlank() }?.let {
                            Text(
                                it,
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        Text(
                            if (p.peer.length > 20) p.peer.take(20) + "…" else p.peer,
                            fontFamily = FontFamily.Monospace,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                },
                trailingContent = {
                    Column(horizontalAlignment = Alignment.End) {
                        Text(stringResource(R.string.dl_peer_pieces, DlFormat.count(p.pieces)), style = MaterialTheme.typography.bodySmall)
                        if (rates.isNotEmpty()) Text(rates, style = MaterialTheme.typography.bodySmall)
                    }
                },
            )
            HorizontalDivider()
        }
    }
}

@Composable
private fun FilesTab(detail: JobDetail?) {
    val files = detail?.files.orEmpty()
    val top = commonTop(files.map { it.path })
    LazyColumn(Modifier.fillMaxSize().testTag("job-files")) {
        items(files, key = { it.path }) { f ->
            val frac = when {
                (f.size ?: 0) > 0 -> (f.done.toDouble() / f.size!!).coerceIn(0.0, 1.0)
                f.state == "held" || f.state == "written" -> 1.0
                else -> 0.0
            }
            ListItem(
                headlineContent = {
                    Text(
                        if (top.isEmpty()) f.path else f.path.removePrefix("$top/"),
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                supportingContent = {
                    if (f.state == "missing") {
                        Text(stringResource(R.string.dl_missing), color = MaterialTheme.colorScheme.tertiary)
                    } else {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            LinearProgressIndicator(
                                progress = { frac.toFloat() },
                                modifier = Modifier.weight(1f),
                                drawStopIndicator = {},
                            )
                            Spacer(Modifier.width(8.dp))
                            Text(DlFormat.percent(frac), style = MaterialTheme.typography.labelSmall)
                        }
                    }
                },
                // One width for every size, so the bars end in one column.
                trailingContent = {
                    Text(
                        DlFormat.size(f.size),
                        style = MaterialTheme.typography.bodySmall,
                        textAlign = TextAlign.End,
                        modifier = Modifier.widthIn(min = 64.dp),
                    )
                },
            )
            HorizontalDivider()
        }
    }
}

@Composable
private fun PiecesTab(row: TransferRow, p: Pieces?) {
    if (p == null) return
    if (p.total == 0L) {
        EmptyLine(if (nothingFetched(row, p)) R.string.dl_nothing_fetched else R.string.dl_no_pieces)
        return
    }
    val held = MaterialTheme.colorScheme.primary
    val arriving = MaterialTheme.colorScheme.tertiary
    val missing = MaterialTheme.colorScheme.surfaceVariant
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp)) {
        Text(
            stringResource(
                R.string.dl_pieces_line,
                pluralStringResource(R.plurals.dl_pieces, p.total.toInt(), DlFormat.count(p.total)),
                DlFormat.pieceSize(p.size),
                DlFormat.count(p.held),
            ),
            style = MaterialTheme.typography.bodyMedium,
        )
        Row(Modifier.padding(vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Legend(held, stringResource(R.string.dl_held))
            Legend(arriving, stringResource(R.string.dl_arriving))
            Legend(missing, stringResource(R.string.dl_missing))
        }
        BoxWithConstraints(Modifier.fillMaxWidth().testTag("job-pieces")) {
            val cell = 9.dp
            val gap = 2.dp
            val density = LocalDensity.current
            val perRow = ((maxWidth + gap) / (cell + gap)).toInt().coerceAtLeast(1)
            val rows = (p.map.length + perRow - 1) / perRow
            Canvas(Modifier.fillMaxWidth().height((cell + gap) * rows)) {
                val c = with(density) { cell.toPx() }
                val g = with(density) { gap.toPx() }
                p.map.forEachIndexed { i, m ->
                    val x = (i % perRow) * (c + g)
                    val y = (i / perRow) * (c + g)
                    drawRoundRect(
                        color = when (m) {
                            'H' -> held
                            'A' -> arriving
                            else -> missing
                        },
                        topLeft = Offset(x, y),
                        size = Size(c, c),
                        cornerRadius = CornerRadius(c / 5),
                    )
                }
            }
        }
    }
}

@Composable
private fun Legend(color: Color, label: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(10.dp).background(color))
        Spacer(Modifier.width(6.dp))
        Text(label, style = MaterialTheme.typography.bodySmall)
    }
}

/** A finished download that fetched nothing: every file was already here. */
private fun nothingFetched(row: TransferRow, p: Pieces?): Boolean = row.state == "done" && (p?.total ?: 0L) == 0L

/** The one line an empty tab shows. */
@Composable
private fun EmptyLine(text: Int) {
    Text(
        stringResource(text),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(16.dp).testTag("job-empty"),
    )
}
