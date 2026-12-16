package io.github.defvs.sazanami.library

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.launch
import kotlinx.serialization.serializer

/** How many of an artist's tracks the page shows until Show all. */
private const val SOME_TRACKS = 5

/** An artist's page: what is read, and all their tracks once Show all is chosen. */
class ArtistModel(private val api: SznApi, val name: String) : ViewModel() {
    var page by mutableStateOf<ArtistPage?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var allTracks by mutableStateOf(false)
        private set
    val tracks = Pager(api, serializer<BrowsePage<TrackRow>>(), 200) {}
    val picks = TrackPicks()

    suspend fun load() {
        when (val r = api.get<ArtistPage>("/api/artist?name=" + enc(name))) {
            is ApiResult.Ok -> {
                if (r.value != page) page = r.value
                error = null
            }
            is ApiResult.Failure -> if (page == null) error = r.message
        }
        if (allTracks) tracks.refresh()
    }

    /** Shows every track of theirs, newest release first, a page at a time (or only the first few again). */
    fun showAll(on: Boolean) {
        allTracks = on
        picks.end()
        viewModelScope.launch {
            tracks.reset(if (on) "/api/browse?kind=tracks&artist=${enc(name)}&sort=date&desc=true" else null)
        }
    }

    /** The tracks shown. */
    val shown: List<TrackRow>
        get() = if (allTracks) tracks.items else page?.tracks?.items.orEmpty().take(SOME_TRACKS)
}

/** An artist: their picture, name and facts, Play; their tracks, releases, the releases they appear on, their signers. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ArtistScreen(nav: Navigator, name: String) {
    val services = LocalAppServices.current
    val model = viewModel(key = "artist:$name") { ArtistModel(services.api, name) }
    val snackbar = remember { SnackbarHostState() }
    val actions = rememberLibActions(nav, snackbar)
    val now by LibPlayer.current.nowPlaying.collectAsStateWithLifecycle()
    var menu by remember { mutableStateOf<LibMenu?>(null) }
    val grid = rememberLazyGridState()
    val scrolled by remember { derivedStateOf { grid.firstVisibleItemIndex > 0 } }

    LaunchedEffect(Unit) { model.load() }
    WatchLibrary { model.load() }
    BackHandler(enabled = model.picks.on) { model.picks.end() }
    LoadOnScroll(grid, 30, model.allTracks) { if (model.allTracks) model.tracks.more() }

    val a = model.page
    Scaffold(
        topBar = {
            if (model.picks.on) {
                val shown = model.shown
                TracksPickBar(
                    picked = model.picks.size,
                    pickable = shown.count { !it.held },
                    onAll = { model.picks.all(shown, it) },
                    onCancel = { model.picks.end() },
                    onPlay = { actions.play(model.picks.inOrder(shown), 0) },
                    onDownload = {
                        actions.downloadTracks(model.picks.inOrder(shown))
                        model.picks.end()
                    },
                )
            } else {
                TopAppBar(
                    navigationIcon = {
                        if (nav.canPop) {
                            IconButton(onClick = { nav.back() }) {
                                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                            }
                        }
                    },
                    title = { if (scrolled) Text(a?.name?.ifEmpty { null } ?: name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                )
            }
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        when {
            a == null && model.error != null -> ListMessage(model.error.orEmpty(), Modifier.padding(padding), error = true)
            a == null -> Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            else -> BoxWithConstraints(Modifier.padding(padding).fillMaxSize()) {
                val wide = maxWidth >= 600.dp
                val cols = perRow(maxWidth)
                val total = a.tracks.total
                val releasesTitle = stringResource(R.string.lib_releases)
                val appearsTitle = stringResource(R.string.lib_appears_on_title)
                LazyVerticalGrid(
                    columns = GridCells.Fixed(cols),
                    state = grid,
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    fullItem(key = "head") { ArtistHead(model, a, name, wide, actions) }
                    if (total > 0) {
                        fullItem(key = "tracks-head") {
                            SectionHeader(
                                stringResource(R.string.lib_tracks),
                                total,
                                if (!model.allTracks && total > SOME_TRACKS) ({ model.showAll(true) }) else null,
                            )
                        }
                        val shown = model.shown
                        itemsIndexed(shown, key = { _, t -> "t:" + t.key }, span = { _, _ -> GridItemSpan(maxLineSpan) }) { i, t ->
                            val picks = model.picks
                            TrackItem(
                                t,
                                onClick = { if (picks.on) picks.toggle(t) else actions.play(shown, i) },
                                onLongClick = { if (picks.on) picks.toggle(t) else picks.start(t) },
                                onArtist = actions::openArtist,
                                onRelease = { actions.openRelease(t.release.id) },
                                picked = if (picks.on) t in picks else null,
                                playing = now?.let { it.pcmId == t.pcmId && it.releaseId == t.release.id } == true,
                            )
                        }
                        if (model.allTracks) {
                            pagerTail(model.tracks)
                            fullItem(key = "fewer") {
                                Row(Modifier.padding(horizontal = 8.dp)) {
                                    TextButton(onClick = { model.showAll(false) }) { Text(stringResource(R.string.lib_show_fewer)) }
                                }
                            }
                        }
                    }
                    releases("rel", releasesTitle, a.releases, actions) { menu = LibMenu.ForRelease(it) }
                    releases("app", appearsTitle, a.appears, actions) { menu = LibMenu.ForRelease(it) }
                    val signers = (a.releases + a.appears).mapNotNull { it.signer }.distinctBy { it.key }
                    if (signers.isNotEmpty()) {
                        fullItem(key = "signers") {
                            Column {
                                SectionHeader(stringResource(R.string.lib_signed_by_title), signers.size, null)
                                UserRowList(signers, actions)
                            }
                        }
                    }
                }
            }
        }
    }
    menu?.let { LibMenuSheet(it, actions) { menu = null } }
}

@Composable
private fun ArtistHead(model: ArtistModel, a: ArtistPage, name: String, wide: Boolean, actions: LibActions) {
    val covers = a.covers.ifEmpty { (a.releases + a.appears).mapNotNull { it.thumb }.take(4) }
    Row(Modifier.padding(horizontal = 8.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        ArtistPicture(a.name.ifEmpty { name }, covers, Modifier.width(if (wide) 200.dp else 112.dp))
        Column(Modifier.weight(1f)) {
            Text(
                a.name.ifEmpty { name },
                style = if (wide) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.height(4.dp))
            val total = a.tracks.total
            val tracks = pluralStringResource(R.plurals.lib_tracks, total, LibFmt.count(total.toLong())) +
                (if (a.seconds > 0) ", " + LibFmt.total(a.seconds) else "")
            Text(
                listOf(
                    if (a.releases.isNotEmpty()) pluralStringResource(R.plurals.lib_releases, a.releases.size, LibFmt.count(a.releases.size.toLong())) else "",
                    if (a.appears.isNotEmpty()) pluralStringResource(R.plurals.lib_on_other_releases, a.appears.size, LibFmt.count(a.appears.size.toLong())) else "",
                    tracks,
                ).filter { it.isNotEmpty() }.joinToString(" · "),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(12.dp))
            Button(
                onClick = { actions.play(if (model.allTracks) model.tracks.items.toList() else a.tracks.items, 0) },
                enabled = a.tracks.items.isNotEmpty(),
            ) {
                Icon(Icons.Filled.PlayArrow, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.lib_play))
            }
        }
    }
}

/** An item across the grid's width. */
internal fun LazyGridScope.fullItem(key: String, content: @Composable () -> Unit) {
    item(key = key, span = { GridItemSpan(maxLineSpan) }) { content() }
}

/** A section of release tiles in the grid: its header, then the tiles. */
internal fun LazyGridScope.releases(
    key: String,
    title: String,
    list: List<ReleaseRow>,
    actions: LibActions,
    count: Int = list.size,
    onMenu: (ReleaseRow) -> Unit,
) {
    if (list.isEmpty()) return
    fullItem(key = "$key-head") { SectionHeader(title, count, null) }
    items(list, key = { "$key:" + it.id }) { r ->
        ReleaseTile(r, { actions.openRelease(r.id) }, { onMenu(r) })
    }
}

/** A row of users (Signed by, Trusts, Trusted by). */
@Composable
internal fun UserRowList(list: List<UserRow>, actions: LibActions, size: Dp = 64.dp) {
    LazyRow(contentPadding = PaddingValues(horizontal = 4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        items(list, key = { it.key }) { u ->
            UserTile(u, LibState.mainKey, { actions.openUser(u.key) }, size = size)
        }
    }
}
