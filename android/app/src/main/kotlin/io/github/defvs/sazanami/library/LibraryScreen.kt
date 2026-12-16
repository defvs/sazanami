package io.github.defvs.sazanami.library

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Sort
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.VerifiedUser
import androidx.compose.material3.AppBarWithSearch
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SearchBarDefaults
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSearchBarState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.core.findActivity
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.nav.LibraryMenu
import io.github.defvs.sazanami.nav.MenuContext
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.nav.Tab
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

/** The width under which a tile does not shrink (phones show three per row). */
internal val TILE = 108.dp

/** The list wide enough to keep the filters beside the results. */
private val FILTERS_BESIDE = 720.dp

/**
 * The Library tab: a search, the chips (users, releases, tracks, artists), the filters and sort; the start's
 * sections or what a search finds, or one category a page at a time. Long press opens a release's or a track's
 * menu; in Tracks it picks tracks to play or download.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryScreen(nav: Navigator) {
    val services = LocalAppServices.current
    val context = LocalContext.current
    val model = viewModel { LibraryModel(services.api, LibPrefs(context.applicationContext)) }
    val snackbar = remember { SnackbarHostState() }
    val actions = rememberLibActions(nav, snackbar, fromList = true)
    val nodeState by services.node.state.collectAsStateWithLifecycle()
    val running = nodeState is NodeState.Running
    val syncing by LibSync.syncing.collectAsStateWithLifecycle()
    val status by LibState.status.collectAsStateWithLifecycle()
    var menu by remember { mutableStateOf<LibMenu?>(null) }
    var showFilters by rememberSaveable { mutableStateOf(false) }
    val search = rememberTextFieldState(model.query)
    val lifecycle = LocalLifecycleOwner.current.lifecycle

    LaunchedEffect(search) {
        snapshotFlow { search.text.toString() }.collect { model.changeQuery(it) }
    }
    // While on screen: what is shown read again in place when the library changed, and every 30 s (3 s while the
    // node reads tags) as on the desktop.
    LaunchedEffect(running) {
        if (!running) return@LaunchedEffect
        LibState.poll(services.api)
        if (!model.start()) model.refresh()
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            var last = SystemClock.elapsedRealtime()
            while (true) {
                delay(1_000)
                val now = SystemClock.elapsedRealtime()
                if (now - last >= if (model.reading) 3_000 else 30_000) {
                    model.refresh()
                    last = now
                }
            }
        }
    }
    if (running) WatchLibrary { model.refresh() }

    // Back: out of picking, then back to the start's sections, then the search cleared.
    val onTop = nav.top == Route.Library
    BackHandler(enabled = onTop && (model.picking || model.category != Category.All || model.query.isNotEmpty())) {
        when {
            model.picking -> model.endPicking()
            model.category != Category.All -> model.showCategory(model.category)
            else -> search.clearText()
        }
    }

    // What the page beside the list shows (wide screens), to mark it in the list.
    val beside = nav.stack(Tab.Start).lastOrNull()
    val selected = when (beside) {
        is Route.Release -> "r:" + beside.id.substringBefore("?record=")
        is Route.ReleaseFiles -> "r:" + beside.id
        is Route.ReleaseVersions -> "r:" + beside.id
        is Route.ReleaseNotes -> "r:" + beside.id
        is Route.Artist -> "a:" + beside.name
        is Route.User -> "u:" + beside.key
        else -> null
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth >= FILTERS_BESIDE
        Scaffold(
            topBar = {
                Column {
                    if (model.picking) {
                        PickBar(model, actions)
                    } else {
                        SearchBar(nav, model, search, wide, snackbar, onFilters = { showFilters = true })
                    }
                    if (syncing) {
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    } else {
                        Spacer(Modifier.height(4.dp))
                    }
                    Chips(model)
                }
            },
            snackbarHost = { SnackbarHost(snackbar) },
        ) { padding ->
            Box(Modifier.padding(padding).fillMaxSize()) {
                if (!running) {
                    NodeStateView(nodeState) { services.node.start() }
                } else {
                    Row(Modifier.fillMaxSize()) {
                        if (wide) {
                            Column(Modifier.width(260.dp).fillMaxHeight()) {
                                FiltersHead(model)
                                FilterContent(model, Modifier.weight(1f).verticalScroll(rememberScrollState()))
                            }
                            VerticalDivider()
                        }
                        Results(model, actions, status.identity, selected, { menu = it }, Modifier.weight(1f))
                    }
                }
            }
        }
        if (showFilters && !wide) FiltersSheet(model) { showFilters = false }
    }
    menu?.let { LibMenuSheet(it, actions) { menu = null } }
}

// ---- Bars -----------------------------------------------------------------------------------------------------------

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SearchBar(
    nav: Navigator,
    model: LibraryModel,
    search: androidx.compose.foundation.text.input.TextFieldState,
    wide: Boolean,
    snackbar: SnackbarHostState,
    onFilters: () -> Unit,
) {
    val focus = LocalFocusManager.current
    val services = LocalAppServices.current
    val scope = rememberCoroutineScope()
    val activity = LocalContext.current.findActivity()
    var sortOpen by remember { mutableStateOf(false) }
    var moreOpen by remember { mutableStateOf(false) }
    AppBarWithSearch(
        state = rememberSearchBarState(),
        inputField = {
            SearchBarDefaults.InputField(
                state = search,
                onSearch = { focus.clearFocus() },
                expanded = false,
                onExpandedChange = {},
                placeholder = { Text(stringResource(R.string.lib_search)) },
                leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                trailingIcon = if (search.text.isNotEmpty()) {
                    {
                        IconButton(onClick = { search.clearText() }) {
                            Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.lib_clear_search))
                        }
                    }
                } else {
                    null
                },
            )
        },
        actions = {
            if (!wide) {
                IconButton(onClick = onFilters) {
                    BadgedBox(badge = { if (model.filtered) Badge() }) {
                        Icon(Icons.Filled.FilterList, contentDescription = stringResource(R.string.lib_filters))
                    }
                }
            }
            Box {
                IconButton(onClick = { sortOpen = true }) {
                    Icon(Icons.AutoMirrored.Filled.Sort, contentDescription = stringResource(R.string.lib_sort))
                }
                SortMenu(model, sortOpen) { sortOpen = false }
            }
            Box {
                IconButton(onClick = { moreOpen = true }) {
                    Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.menu_more))
                }
                DropdownMenu(expanded = moreOpen, onDismissRequest = { moreOpen = false }) {
                    val ctx = MenuContext(nav, services, scope, snackbar, activity)
                    LibraryMenu.entries.forEach { e ->
                        DropdownMenuItem(
                            text = { Text(stringResource(e.label)) },
                            onClick = {
                                moreOpen = false
                                e.onClick(ctx)
                            },
                        )
                    }
                }
            }
        },
    )
}

/** Picking tracks: Cancel, All, Play, Download N tracks… */
@Composable
private fun PickBar(model: LibraryModel, actions: LibActions) {
    TracksPickBar(
        picked = model.picked.size,
        pickable = model.tracks.items.count { !it.held },
        onAll = { model.pickAll(it) },
        onCancel = { model.endPicking() },
        onPlay = { actions.play(model.pickedInOrder(), 0) },
        onDownload = {
            actions.downloadTracks(model.pickedInOrder())
            model.endPicking()
        },
    )
}

@Composable
private fun Chips(model: LibraryModel) {
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (c in listOf(Category.Users, Category.Releases, Category.Tracks, Category.Artists)) {
            val on = model.category == c
            FilterChip(
                selected = on,
                onClick = { model.showCategory(c) },
                label = { Text(categoryWord(c)) },
                leadingIcon = if (on) {
                    { Icon(Icons.Filled.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }
                } else {
                    null
                },
            )
        }
    }
}

@Composable
private fun categoryWord(c: Category): String = when (c) {
    Category.All -> ""
    Category.Users -> stringResource(R.string.lib_users)
    Category.Releases -> stringResource(R.string.lib_releases)
    Category.Tracks -> stringResource(R.string.lib_tracks)
    Category.Artists -> stringResource(R.string.lib_artists)
}

@Composable
private fun SortMenu(model: LibraryModel, open: Boolean, onDismiss: () -> Unit) {
    DropdownMenu(expanded = open, onDismissRequest = onDismiss) {
        val sorts = buildList {
            add(Sort.Relevance)
            add(Sort.Date)
            add(Sort.Title)
            add(Sort.Artist)
            if (model.category == Category.Tracks) {
                add(Sort.Release)
                add(Sort.Length)
            }
        }
        for (s in sorts) {
            DropdownMenuItem(
                text = { Text(sortWord(s)) },
                leadingIcon = { RadioButton(selected = model.sort == s, onClick = null) },
                onClick = { model.changeSort(s) },
            )
        }
        HorizontalDivider()
        for (d in listOf(false, true)) {
            DropdownMenuItem(
                text = { Text(stringResource(if (d) R.string.lib_descending else R.string.lib_ascending)) },
                leadingIcon = { RadioButton(selected = model.desc == d, onClick = null) },
                onClick = { model.changeDesc(d) },
            )
        }
    }
}

@Composable
private fun sortWord(s: Sort): String = stringResource(
    when (s) {
        Sort.Relevance -> R.string.lib_sort_relevance
        Sort.Date -> R.string.lib_sort_date
        Sort.Title -> R.string.lib_sort_title
        Sort.Artist -> R.string.lib_sort_artist
        Sort.Release -> R.string.lib_sort_release
        Sort.Length -> R.string.lib_sort_length
    },
)

// ---- Filters ----------------------------------------------------------------------------------------------------------

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun FiltersSheet(model: LibraryModel, onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState()) {
        FiltersHead(model)
        FilterContent(model, Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding())
    }
}

@Composable
private fun FiltersHead(model: LibraryModel) {
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(stringResource(R.string.lib_filters), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
        TextButton(onClick = { model.resetFilters() }, enabled = model.filtered) { Text(stringResource(R.string.lib_reset)) }
    }
}

/** The filters (the desktop's filter pane): Show, From, Type, Format, Released. */
@Composable
private fun FilterContent(model: LibraryModel, modifier: Modifier = Modifier) {
    val f = model.filters
    Column(modifier.padding(bottom = 16.dp)) {
        FilterGroup(stringResource(R.string.lib_filter_show))
        for (cls in SHOW_ORDER) {
            CheckRow(classWord(cls), cls !in f.hidden, { ClassSwatch(cls) }) { on ->
                model.changeFilters(f.copy(hidden = if (on) f.hidden - cls else f.hidden + cls))
            }
        }
        FilterGroup(stringResource(R.string.lib_filter_from))
        val sources = buildList {
            add(Triple("public", stringResource(R.string.lib_public), "net"))
            add(Triple("unsigned", classWord("local"), "local"))
            for (g in model.sourceGroups()) add(Triple(g.id, g.name, "group"))
        }
        for ((key, label, swatch) in sources) {
            CheckRow(label, key !in f.sourcesOff, { ClassSwatch(swatch) }) { on ->
                model.changeFilters(f.copy(sourcesOff = if (on) f.sourcesOff - key else f.sourcesOff + key))
            }
        }
        FilterGroup(stringResource(R.string.lib_filter_type))
        for (k in KIND_ORDER) {
            CheckRow(kindWord(k), k !in f.kindsOff, null) { on ->
                model.changeFilters(f.copy(kindsOff = if (on) f.kindsOff - k else f.kindsOff + k))
            }
        }
        if (model.formats.isNotEmpty()) {
            FilterGroup(stringResource(R.string.lib_filter_format))
            for (fm in model.formats) {
                CheckRow(stringResource(R.string.lib_flac, fm), fm !in f.formatsOff, null) { on ->
                    model.changeFilters(f.copy(formatsOff = if (on) f.formatsOff - fm else f.formatsOff + fm))
                }
            }
        }
        FilterGroup(stringResource(R.string.lib_filter_released))
        Row(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            YearField(stringResource(R.string.lib_from), f.yearFrom, Modifier.weight(1f)) { model.changeFilters(model.filters.copy(yearFrom = it)) }
            YearField(stringResource(R.string.lib_to), f.yearTo, Modifier.weight(1f)) { model.changeFilters(model.filters.copy(yearTo = it)) }
        }
    }
}

@Composable
private fun FilterGroup(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(start = 20.dp, top = 16.dp, bottom = 4.dp),
    )
}

@Composable
private fun CheckRow(label: String, checked: Boolean, swatch: (@Composable () -> Unit)?, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { onChange(!checked) }.padding(horizontal = 8.dp).height(48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(checked = checked, onCheckedChange = onChange)
        if (swatch != null) {
            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) { swatch() }
            Spacer(Modifier.width(12.dp))
        }
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}

/** A class's swatch: a cover square for what the cover itself shows (here), the mark for the others. */
@Composable
private fun ClassSwatch(cls: String) {
    val icon: ImageVector? = when (cls) {
        "net" -> Icons.Filled.Public
        "unshared" -> Icons.Filled.Lock
        "own" -> Icons.Filled.Person
        "trusted" -> Icons.Filled.VerifiedUser
        "group" -> Icons.Filled.Groups
        else -> null
    }
    if (icon != null) {
        Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
    } else {
        Box(
            Modifier.size(18.dp).then(if (cls == "local") Modifier.alpha(0.45f) else Modifier)
                .clip(RoundedCornerShape(4.dp)).background(MaterialTheme.colorScheme.tertiaryContainer),
        )
    }
}

@Composable
private fun YearField(label: String, value: Int, modifier: Modifier, onSet: (Int) -> Unit) {
    var text by remember(value) { mutableStateOf(if (value > 0) value.toString() else "") }
    OutlinedTextField(
        value = text,
        onValueChange = { v ->
            val digits = v.filter { it.isDigit() }.take(4)
            text = digits
            if (digits.length == 4 || digits.isEmpty()) onSet(digits.toIntOrNull()?.takeIf { it >= 1000 } ?: 0)
        },
        label = { Text(label) },
        placeholder = { Text(stringResource(R.string.lib_year)) },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        modifier = modifier,
    )
}

// ---- Results ------------------------------------------------------------------------------------------------------------

/** How many tiles fit in a row of [width]. */
internal fun perRow(width: Dp): Int = ((width - 16.dp) / TILE).toInt().coerceAtLeast(2)

@Composable
private fun Results(
    model: LibraryModel,
    actions: LibActions,
    mainKey: String,
    selected: String?,
    onMenu: (LibMenu) -> Unit,
    modifier: Modifier = Modifier,
) {
    BoxWithConstraints(modifier.fillMaxSize()) {
        val cols = perRow(maxWidth)
        val phone = maxWidth < 600.dp
        when (model.category) {
            Category.All -> AllResults(model, actions, mainKey, selected, onMenu, cols, phone)
            Category.Releases -> PagedGrid(model, model.releases, cols) {
                items(model.releases.items, key = { "r:" + it.id }) { r ->
                    ReleaseTile(r, { actions.openRelease(r.id) }, { onMenu(LibMenu.ForRelease(r)) }, selected = selected == "r:" + r.id)
                }
                pagerTail(model.releases)
            }
            Category.Users -> PagedGrid(model, model.users, cols) {
                items(model.users.items, key = { "u:" + it.key }) { u ->
                    Box(contentAlignment = Alignment.TopCenter) {
                        UserTile(u, mainKey, { actions.openUser(u.key) }, selected = selected == "u:" + u.key)
                    }
                }
                pagerTail(model.users)
            }
            Category.Artists -> PagedGrid(model, model.artists, cols) {
                items(model.artists.items, key = { "a:" + it.name }) { a ->
                    ArtistTile(a, { actions.openArtist(a.name) }, selected = selected == "a:" + a.name)
                }
                pagerTail(model.artists)
            }
            Category.Tracks -> TrackResults(model, actions, onMenu)
        }
    }
}

/** A category's grid, read a page at a time as it scrolls. */
@Composable
private fun PagedGrid(
    model: LibraryModel,
    pager: Pager<*>,
    cols: Int,
    content: LazyGridScope.() -> Unit,
) {
    val state = rememberLazyGridState()
    LoadOnScroll(state, cols * 3, model.category) { model.more() }
    Box(Modifier.fillMaxSize()) {
        LazyVerticalGrid(
            columns = GridCells.Fixed(cols),
            state = state,
            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
            modifier = Modifier.fillMaxSize(),
        ) {
            content()
        }
        Empty(model, pager.ready && pager.items.isEmpty(), pager.loading && pager.items.isEmpty(), pager.error.takeIf { pager.items.isEmpty() })
    }
}

/** Nothing found, a spinner while the first page loads, or why it did not. */
@Composable
private fun Empty(model: LibraryModel, nothing: Boolean, loading: Boolean, error: String?) {
    when {
        error != null -> ListMessage(error, error = true)
        loading -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        nothing || model.none -> ListMessage(stringResource(R.string.lib_nothing_found))
    }
}

/** Tracks: every one, a page at a time; Play plays them all; a long press picks. */
@Composable
private fun TrackResults(model: LibraryModel, actions: LibActions, onMenu: (LibMenu) -> Unit) {
    val p = model.tracks
    val state = rememberLazyGridState()
    val now by LibPlayer.current.nowPlaying.collectAsStateWithLifecycle()
    LoadOnScroll(state, 40, model.category) { model.more() }
    Box(Modifier.fillMaxSize()) {
        LazyVerticalGrid(columns = GridCells.Fixed(1), state = state, modifier = Modifier.fillMaxSize()) {
            if (p.items.isNotEmpty() && !model.picking) {
                item(key = "actions") {
                    Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilledTonalButton(onClick = { actions.play(p.items.toList(), 0) }) {
                            Icon(Icons.Filled.PlayArrow, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.lib_play))
                        }
                    }
                }
            }
            items(p.items, key = { "t:" + it.key }) { t ->
                val picked = if (model.picking) t.key in model.picked else null
                TrackItem(
                    t,
                    onClick = {
                        if (model.picking) model.togglePick(t)
                        else actions.play(p.items.toList(), p.items.indexOf(t))
                    },
                    onLongClick = { if (model.picking) model.togglePick(t) else model.startPicking(t) },
                    onArtist = actions::openArtist,
                    onRelease = { actions.openRelease(t.release.id) },
                    picked = picked,
                    playing = now?.let { it.pcmId == t.pcmId && it.releaseId == t.release.id } == true,
                )
            }
            pagerTail(p)
        }
        Empty(model, p.ready && p.items.isEmpty(), p.loading && p.items.isEmpty(), p.error.takeIf { p.items.isEmpty() })
    }
}

/** The start's sections, or what a search finds: best matches, users, releases, tracks, artists. */
@Composable
private fun AllResults(
    model: LibraryModel,
    actions: LibActions,
    mainKey: String,
    selected: String?,
    onMenu: (LibMenu) -> Unit,
    cols: Int,
    phone: Boolean,
) {
    val a = model.all
    val now by LibPlayer.current.nowPlaying.collectAsStateWithLifecycle()
    val best = remember(a) { a?.best.orEmpty().mapNotNull(::bestRow) }
    val bestTiles = best.filter { it !is TrackRow }
    val bestTracks = best.filterIsInstance<TrackRow>()
    val empty = a != null && best.isEmpty() && a.users.items.isEmpty() && a.releases.items.isEmpty() &&
        a.tracks.items.isEmpty() && a.artists.items.isEmpty()
    Box(Modifier.fillMaxSize()) {
        if (a != null && !empty) {
            LazyVerticalGrid(
                columns = GridCells.Fixed(cols),
                contentPadding = PaddingValues(start = 8.dp, end = 8.dp, bottom = 16.dp),
                modifier = Modifier.fillMaxSize(),
            ) {
                val full: (androidx.compose.foundation.lazy.grid.LazyGridItemSpanScope) -> GridItemSpan = { GridItemSpan(it.maxLineSpan) }
                val trackRow: @Composable (TrackRow, List<TrackRow>) -> Unit = { t, list ->
                    TrackItem(
                        t,
                        onClick = { actions.play(list, list.indexOf(t)) },
                        onLongClick = { onMenu(LibMenu.ForTrack(t, list)) },
                        onArtist = actions::openArtist,
                        onRelease = { actions.openRelease(t.release.id) },
                        playing = now?.let { it.pcmId == t.pcmId && it.releaseId == t.release.id } == true,
                    )
                }
                if (best.isNotEmpty()) {
                    item(key = "h:best", span = full) { SectionHeader(stringResource(R.string.lib_best_matches), null, null) }
                    items(bestTiles, key = { "b:" + bestKey(it) }) { b ->
                        when (b) {
                            is ReleaseRow -> ReleaseTile(b, { actions.openRelease(b.id) }, { onMenu(LibMenu.ForRelease(b)) }, selected = selected == "r:" + b.id)
                            is ArtistRow -> ArtistTile(b, { actions.openArtist(b.name) }, selected = selected == "a:" + b.name)
                            is UserRow -> Box(contentAlignment = Alignment.TopCenter) {
                                UserTile(b, mainKey, { actions.openUser(b.key) }, selected = selected == "u:" + b.key)
                            }
                        }
                    }
                    items(bestTracks, key = { "bt:" + it.key }, span = { GridItemSpan(maxLineSpan) }) { t -> trackRow(t, bestTracks) }
                }
                val users = a.users.items
                if (users.isNotEmpty()) {
                    item(key = "h:users", span = full) {
                        SectionHeader(stringResource(R.string.lib_users), a.users.total, showAll(model, Category.Users, a.users.total, users.size))
                    }
                    item(key = "users", span = full) {
                        LazyRow(contentPadding = PaddingValues(horizontal = 4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            items(users, key = { it.key }) { u ->
                                UserTile(u, mainKey, { actions.openUser(u.key) }, selected = selected == "u:" + u.key)
                            }
                        }
                    }
                }
                val releases = a.releases.items.take(cols * 2)
                if (releases.isNotEmpty()) {
                    item(key = "h:releases", span = full) {
                        SectionHeader(stringResource(R.string.lib_releases), a.releases.total, showAll(model, Category.Releases, a.releases.total, releases.size))
                    }
                    items(releases, key = { "r:" + it.id }) { r ->
                        ReleaseTile(r, { actions.openRelease(r.id) }, { onMenu(LibMenu.ForRelease(r)) }, selected = selected == "r:" + r.id)
                    }
                }
                val tracks = a.tracks.items.take(if (phone) 4 else 6)
                if (tracks.isNotEmpty()) {
                    item(key = "h:tracks", span = full) {
                        SectionHeader(stringResource(R.string.lib_tracks), a.tracks.total, showAll(model, Category.Tracks, a.tracks.total, tracks.size))
                    }
                    items(tracks, key = { "t:" + it.key }, span = { GridItemSpan(maxLineSpan) }) { t -> trackRow(t, tracks) }
                }
                val artists = a.artists.items
                if (artists.isNotEmpty()) {
                    item(key = "h:artists", span = full) {
                        SectionHeader(stringResource(R.string.lib_artists), a.artists.total, showAll(model, Category.Artists, a.artists.total, artists.size))
                    }
                    item(key = "artists", span = full) {
                        LazyRow(contentPadding = PaddingValues(horizontal = 4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            items(artists, key = { it.name }) { ar ->
                                ArtistTile(ar, { actions.openArtist(ar.name) }, Modifier.width(TILE + 12.dp), selected = selected == "a:" + ar.name)
                            }
                        }
                    }
                }
            }
        }
        Empty(model, empty, model.allLoading && a == null, model.allError)
    }
}

private fun showAll(model: LibraryModel, c: Category, total: Int, shown: Int): (() -> Unit)? =
    if (total > shown) ({ model.showCategory(c) }) else null

/** A best match as its row. */
private fun bestRow(o: JsonObject): Any? = try {
    when (o["kind"]?.jsonPrimitive?.contentOrNull) {
        "release" -> ApiJson.decodeFromJsonElement(ReleaseRow.serializer(), o)
        "artist" -> ApiJson.decodeFromJsonElement(ArtistRow.serializer(), o)
        "user" -> ApiJson.decodeFromJsonElement(UserRow.serializer(), o)
        "track" -> ApiJson.decodeFromJsonElement(TrackRow.serializer(), o)
        else -> null
    }
} catch (_: Exception) {
    null
}

private fun bestKey(b: Any): String = when (b) {
    is ReleaseRow -> "r:" + b.id
    is ArtistRow -> "a:" + b.name
    is UserRow -> "u:" + b.key
    else -> b.hashCode().toString()
}

// ---- The node -------------------------------------------------------------------------------------------------------

/** The node is not running: starting, stopped, or failed with Start again. */
@Composable
private fun NodeStateView(state: NodeState, onStart: () -> Unit) {
    Column(
        Modifier.fillMaxSize().padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        when (state) {
            is NodeState.Starting, is NodeState.Stopping, is NodeState.NoNode -> {
                CircularProgressIndicator()
                Spacer(Modifier.height(16.dp))
                Text(
                    stringResource(if (state is NodeState.Stopping) R.string.lib_node_stopping else R.string.node_starting),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            is NodeState.Failed -> {
                Text(stringResource(R.string.node_failed), style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.height(8.dp))
                Text(state.message, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.height(16.dp))
                Button(onClick = onStart) { Text(stringResource(R.string.node_retry)) }
            }
            else -> {
                Text(stringResource(R.string.lib_node_stopped), style = MaterialTheme.typography.titleMedium)
                Spacer(Modifier.height(16.dp))
                Button(onClick = onStart) { Text(stringResource(R.string.lib_node_start)) }
            }
        }
    }
}
