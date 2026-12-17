package io.github.defvs.sazanami.review

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.downloads.FetchAnswer
import io.github.defvs.sazanami.downloads.FetchAsk
import io.github.defvs.sazanami.downloads.HoldNode
import io.github.defvs.sazanami.downloads.ReleaseAnswer
import io.github.defvs.sazanami.downloads.TextAnswer
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.launch

/** Where a text comes from. */
sealed interface TextSource {
    /** A file of an import: the lines the node read from it (`texts`). */
    data class Import(val id: String, val path: String) : TextSource

    /** A blob; with [release] and [path], one of a release's files, fetched from peers when not held here. */
    data class Blob(val hash: String, val release: String, val path: String) : TextSource
}

/** The text of a log, cue sheet or playlist, as the desktop's text window reads it. */
class TextVm(private val api: SznApi, private val source: TextSource, private val words: Words) : ViewModel() {
    /** The messages it may show, from the app's strings. */
    data class Words(val noImportFile: String, val noReleaseFile: String, val notFound: String)

    var text by mutableStateOf<String?>(null)
        private set
    var error by mutableStateOf("")
        private set
    var lossy by mutableStateOf(false)
        private set
    /** "artist · title" of the release or import. */
    var subtitle by mutableStateOf("")
        private set

    init {
        viewModelScope.launch { load() }
    }

    private suspend fun load() {
        when (source) {
            is TextSource.Import -> when (val r = api.get<ImportView>("/api/import/${source.id}")) {
                is ApiResult.Ok -> {
                    subtitle = listOfNotNull(r.value.release?.artist, r.value.release?.title).filter { it.isNotBlank() }.joinToString(" · ")
                    val lines = r.value.texts[source.path]
                    if (lines == null) error = words.noImportFile else text = lines.joinToString("\n")
                }
                is ApiResult.Failure -> error = r.message
            }
            is TextSource.Blob -> {
                if (source.release.isEmpty()) {
                    read(source.hash)
                    return
                }
                val rel = when (val r = api.get<ReleaseAnswer>("/api/release/${source.release}")) {
                    is ApiResult.Ok -> r.value
                    is ApiResult.Failure -> {
                        error = r.message
                        return
                    }
                }
                subtitle = listOfNotNull(rel.artist, rel.title).filter { it.isNotBlank() }.joinToString(" · ")
                val f = rel.files.firstOrNull { it.path == source.path }
                val blob = f?.blob
                when {
                    f == null || blob == null -> error = words.noReleaseFile
                    f.held -> read(blob)
                    else -> when (val a = api.post<FetchAnswer, FetchAsk>("/api/files/fetch", FetchAsk(rel.record.orEmpty(), listOf(source.path)))) {
                        is ApiResult.Ok -> {
                            val g = a.value.files.firstOrNull { it.path == source.path }
                            if (g != null && g.held) read(g.blob ?: blob) else error = words.notFound
                        }
                        is ApiResult.Failure -> error = a.message
                    }
                }
            }
        }
    }

    private suspend fun read(blob: String) {
        when (val t = api.get<TextAnswer>("/api/text/$blob")) {
            is ApiResult.Ok -> {
                lossy = t.value.lossy
                text = t.value.text
            }
            is ApiResult.Failure -> error = t.message
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TextScreen(nav: Navigator, source: TextSource, title: String, line: Int = 0) {
    val services = LocalAppServices.current
    val r = LocalResources.current
    val key = when (source) {
        is TextSource.Import -> "text:import:${source.id}:${source.path}"
        is TextSource.Blob -> "text:${source.hash}:${source.release}:${source.path}"
    }
    val vm: TextVm = viewModel(key = key) {
        TextVm(services.api, source, TextVm.Words(r.getString(R.string.txt_no_import_file), r.getString(R.string.txt_no_release_file), r.getString(R.string.txt_not_found)))
    }
    if (source is TextSource.Import) HoldNode(key)
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = { nav.back() }) {
                        Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.dl_close))
                    }
                },
                title = {
                    Column {
                        Text(title, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                        if (vm.subtitle.isNotEmpty()) {
                            Text(vm.subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                },
            )
        },
    ) { padding ->
        val text = vm.text
        Box(Modifier.fillMaxSize().padding(padding)) {
            when {
                vm.error.isNotEmpty() -> Text(vm.error, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp).testTag("text-error"))
                text == null -> CircularProgressIndicator(Modifier.align(Alignment.Center))
                else -> TextBody(text, line, vm.lossy)
            }
        }
    }
}

@Composable
private fun TextBody(text: String, line: Int, lossy: Boolean) {
    val vScroll = rememberScrollState()
    val hScroll = rememberScrollState()
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val mark = MaterialTheme.colorScheme.secondaryContainer
    val shown = remember(text, line, mark) {
        if (line <= 0) {
            buildAnnotatedString { append(text) }
        } else {
            buildAnnotatedString {
                text.split('\n').forEachIndexed { i, l ->
                    if (i > 0) append('\n')
                    if (i == line - 1) withStyle(SpanStyle(background = mark)) { append(l.ifEmpty { " " }) } else append(l)
                }
            }
        }
    }
    // The line asked for, a few lines down from the top.
    LaunchedEffect(layout, line) {
        val l = layout ?: return@LaunchedEffect
        if (line > 0 && line - 1 < l.lineCount) {
            val top = l.getLineTop(maxOf(0, line - 4)).toInt()
            vScroll.scrollTo(top)
        }
    }
    Column(Modifier.fillMaxSize()) {
        if (lossy) {
            Text(stringResource(R.string.txt_lossy), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp))
        }
        SelectionContainer(Modifier.weight(1f).fillMaxWidth()) {
            Text(
                shown,
                fontFamily = FontFamily.Monospace,
                style = MaterialTheme.typography.bodySmall,
                softWrap = false,
                onTextLayout = { layout = it },
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(vScroll)
                    .horizontalScroll(hScroll)
                    .padding(12.dp)
                    .navigationBarsPadding()
                    .testTag("text-body"),
            )
        }
    }
}
