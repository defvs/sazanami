package io.github.defvs.sazanami.review

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.downloads.HoldNode
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** One tag being edited: its name and value as typed. */
data class TagLine(val name: String, val value: String)

/**
 * The tags of one audio file of an import. Changes go to the node 600 ms after the last key (and before leaving),
 * whole: the node takes all of a file's tags or none of them.
 */
class TagEditVm(private val api: SznApi, val id: String, val path: String) : ViewModel() {
    var file by mutableStateOf<TagFile?>(null)
        private set
    var writeFixes by mutableStateOf(true)
        private set
    val lines = mutableStateListOf<TagLine>()
    var error by mutableStateOf("")
        private set
    /** The file's tags were read: until then the editor takes no edits (what it sends replaces the file's tags). */
    var loaded by mutableStateOf(false)
        private set
    private var loading = false
    private var dirty = false
    private var timer: Job? = null
    private val queue = Mutex()

    init {
        load()
    }

    /** Reads the file's tags (again, after a failure: Try again). */
    fun load() {
        if (loaded || loading) return
        loading = true
        error = ""
        viewModelScope.launch {
            when (val r = api.get<TagsView>("/api/import/$id/tags")) {
                is ApiResult.Ok -> {
                    took(r.value, replace = true)
                    loaded = true
                }
                is ApiResult.Failure -> error = r.message
            }
            loading = false
        }
    }

    private fun took(t: TagsView, replace: Boolean) {
        writeFixes = t.writeTagFixes
        file = t.files.firstOrNull { it.path == path }
        if (replace) {
            lines.clear()
            file?.tags?.forEach { lines += TagLine(it.name, it.value) }
        }
    }

    private fun changed() {
        dirty = true
        timer?.cancel()
        timer = viewModelScope.launch {
            delay(600)
            // Past its wait, a flush waits for this send on the queue instead of cancelling it.
            timer = null
            send(null)
        }
    }

    fun set(i: Int, name: String? = null, value: String? = null) {
        if (!loaded || i !in lines.indices) return
        val t = lines[i]
        lines[i] = TagLine(name ?: t.name, value ?: t.value)
        changed()
    }

    fun add() {
        if (!loaded) return
        lines += TagLine("", "")
        changed()
    }

    fun remove(i: Int) {
        if (!loaded || i !in lines.indices) return
        lines.removeAt(i)
        changed()
    }

    private fun sent(): List<Tag> = lines.filter { it.name.isNotBlank() }.map { Tag(it.name.trim().uppercase(), it.value) }

    /** Sends the changes made here (and [all], a tag for every audio file); false when the node refused them. */
    suspend fun flush(all: Tag? = null): Boolean {
        timer?.cancel()
        timer = null
        return send(all)
    }

    private suspend fun send(all: Tag?): Boolean {
        return queue.withLock {
            if (!loaded || (!dirty && all == null)) return@withLock true
            val body = TagsPost(files = if (dirty) listOf(TagsPostFile(path, sent())) else emptyList(), all = all)
            dirty = false
            when (val r = api.post<TagsView, TagsPost>("/api/import/$id/tags", body)) {
                is ApiResult.Ok -> {
                    error = ""
                    // After "Set on all tracks" this file shows the node's tags, unless changed here since.
                    took(r.value, replace = all != null && !dirty)
                    true
                }
                is ApiResult.Failure -> {
                    error = r.message
                    dirty = true
                    false
                }
            }
        }
    }

    /** The tag at [i] on every audio file of the import. */
    fun toAll(i: Int) {
        val t = lines.getOrNull(i) ?: return
        if (t.name.isBlank()) return
        viewModelScope.launch { flush(Tag(t.name.trim().uppercase(), t.value)) }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TagEditorScreen(nav: Navigator, id: String, path: String) {
    val services = LocalAppServices.current
    val vm: TagEditVm = viewModel(key = "tags:$id:$path") { TagEditVm(services.api, id, path) }
    HoldNode("tags:$id")
    val scope = rememberCoroutineScope()
    var focused by remember { mutableIntStateOf(-1) }
    // What was typed reaches the node before the review reads it again.
    val leave: () -> Unit = { scope.launch { if (vm.flush()) nav.back() } }
    BackHandler(onBack = leave)

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = leave) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                title = { Text(stringResource(R.string.rev_tags_title)) },
            )
        },
    ) { padding ->
        LazyColumn(
            Modifier.fillMaxSize().padding(padding).imePadding().testTag("tag-editor"),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(path, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.MiddleEllipsis)
                    val f = vm.file
                    if (vm.writeFixes && f != null && !f.writable) {
                        Row(verticalAlignment = Alignment.Top) {
                            Icon(Icons.Filled.Warning, contentDescription = null, tint = warnColor(), modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(8.dp))
                            Text(f.why.orEmpty(), style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                }
            }
            itemsIndexed(vm.lines) { i, t ->
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.testTag("tag-row")) {
                    OutlinedTextField(
                        value = t.name,
                        onValueChange = { vm.set(i, name = it) },
                        placeholder = { Text(stringResource(R.string.rev_tag_name)) },
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false),
                        modifier = Modifier.weight(0.4f).onFocusChanged { if (it.isFocused) focused = i },
                    )
                    Spacer(Modifier.width(8.dp))
                    OutlinedTextField(
                        value = t.value,
                        onValueChange = { vm.set(i, value = it) },
                        placeholder = { Text(stringResource(R.string.rev_tag_value)) },
                        singleLine = true,
                        modifier = Modifier.weight(0.6f).onFocusChanged { if (it.isFocused) focused = i },
                    )
                    IconButton(onClick = {
                        vm.remove(i)
                        focused = -1
                    }) {
                        Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.rev_tag_remove))
                    }
                }
            }
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (vm.error.isNotEmpty()) {
                        Text(vm.error, color = MaterialTheme.colorScheme.error, modifier = Modifier.testTag("tag-error"))
                    }
                    if (!vm.loaded && vm.error.isNotEmpty()) {
                        OutlinedButton(onClick = vm::load, modifier = Modifier.testTag("tag-retry")) {
                            Text(stringResource(R.string.setup_try_again))
                        }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(onClick = {
                            vm.add()
                            focused = vm.lines.lastIndex
                        }, enabled = vm.loaded) {
                            Icon(Icons.Filled.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.rev_tag_add))
                        }
                        OutlinedButton(
                            onClick = { vm.toAll(focused) },
                            enabled = vm.lines.getOrNull(focused)?.name?.isNotBlank() == true,
                            modifier = Modifier.testTag("tag-all"),
                        ) { Text(stringResource(R.string.rev_tag_all)) }
                    }
                }
            }
        }
    }
}
