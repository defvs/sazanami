package io.github.defvs.sazanami.player

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.QueueMusic
import androidx.compose.material.icons.filled.Album
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material.icons.filled.RepeatOne
import androidx.compose.material.icons.filled.Shuffle
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route

/**
 * The player, full screen ([Route.Player]): the cover, the track with links to its artist and release, the
 * position over what has arrived, the controls (shuffle, previous, play or pause, next, repeat), the queue in a
 * bottom sheet (beside the player on wide screens), and a menu (open the release or the artist, download the
 * track). It closes when the queue is cleared.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PlayerScreen(nav: Navigator, queueOpen: MutableState<Boolean> = rememberSaveable { mutableStateOf(false) }) {
    val player = LocalAppServices.current.player
    val state by player.state.collectAsStateWithLifecycle()
    var menu by rememberSaveable { mutableStateOf(false) }
    var queue by queueOpen

    // The queue was cleared (stopped from the notification, or Clear queue): nothing to show.
    var wasActive by remember { mutableStateOf(state.active) }
    LaunchedEffect(state.active) {
        if (wasActive && !state.active && nav.top == Route.Player) nav.back()
        wasActive = state.active
    }

    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
        BoxWithConstraints(Modifier.windowInsetsPadding(WindowInsets.safeDrawing)) {
            val wide = maxWidth >= 840.dp
            val landscape = !wide && maxWidth > maxHeight && maxHeight < 560.dp
            Column(Modifier.fillMaxSize()) {
                TopAppBar(
                    title = {},
                    navigationIcon = {
                        IconButton(onClick = { nav.back() }) {
                            Icon(Icons.Filled.KeyboardArrowDown, contentDescription = stringResource(R.string.player_close))
                        }
                    },
                    actions = {
                        if (!wide) {
                            IconButton(onClick = { queue = true }, enabled = state.active) {
                                Icon(
                                    Icons.AutoMirrored.Filled.QueueMusic,
                                    contentDescription = stringResource(R.string.player_queue),
                                )
                            }
                        }
                        IconButton(onClick = { menu = true }, enabled = state.current != null) {
                            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.player_more))
                        }
                    },
                    colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.surface),
                    windowInsets = WindowInsets(0),
                )
                val track = state.current
                when {
                    track == null -> NothingPlays(Modifier.weight(1f).fillMaxWidth())
                    wide -> Row(Modifier.weight(1f)) {
                        PlayerColumn(state, track, player, nav, Modifier.weight(1f).fillMaxHeight())
                        VerticalDivider()
                        Column(Modifier.width(400.dp).fillMaxHeight()) {
                            QueueHeader(player)
                            QueueList(state, player, Modifier.weight(1f))
                        }
                    }
                    landscape -> PlayerRow(state, track, player, nav, Modifier.weight(1f))
                    else -> PlayerColumn(state, track, player, nav, Modifier.weight(1f))
                }
            }
        }
    }

    val current = state.current
    if (menu && current != null) {
        PlayerMenu(current, nav, onDismiss = { menu = false })
    }
    if (queue && state.active) {
        ModalBottomSheet(onDismissRequest = { queue = false }, sheetState = rememberModalBottomSheetState()) {
            QueueHeader(player)
            QueueList(state, player, Modifier.fillMaxWidth().navigationBarsPadding())
        }
    }
}

/** Phones upright, tablets: the cover above the track and the controls. */
@Composable
private fun PlayerColumn(
    state: PlayerState,
    track: PlayerTrack,
    player: PlayerController,
    nav: Navigator,
    modifier: Modifier,
) {
    Column(
        modifier.padding(horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Box(Modifier.weight(1f, fill = false).padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
            TrackCover(
                track.picture,
                fallback = track.thumb,
                size = null,
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier.widthIn(max = 520.dp).fillMaxWidth().aspectRatio(1f, matchHeightConstraintsFirst = true),
            )
        }
        Column(Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
            Spacer(Modifier.height(16.dp))
            TrackDetails(state, track, nav)
            Spacer(Modifier.height(16.dp))
            SeekBar(player)
            Spacer(Modifier.height(8.dp))
            Controls(state, player)
            Spacer(Modifier.height(24.dp))
        }
    }
}

/** Phones on their side: the cover beside the track and the controls. */
@Composable
private fun PlayerRow(
    state: PlayerState,
    track: PlayerTrack,
    player: PlayerController,
    nav: Navigator,
    modifier: Modifier,
) {
    Row(
        modifier
            .fillMaxWidth()
            .padding(start = 24.dp, end = 24.dp, bottom = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TrackCover(
            track.picture,
            fallback = track.thumb,
            size = null,
            shape = RoundedCornerShape(12.dp),
            modifier = Modifier.fillMaxHeight().aspectRatio(1f, matchHeightConstraintsFirst = true),
        )
        Spacer(Modifier.width(24.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.Center) {
            TrackDetails(state, track, nav)
            Spacer(Modifier.height(8.dp))
            SeekBar(player)
            Controls(state, player)
        }
    }
}

@Composable
private fun NothingPlays(modifier: Modifier) {
    Box(modifier, contentAlignment = Alignment.Center) {
        Icon(
            Icons.Filled.MusicNote,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(64.dp),
        )
    }
}

/** The title, the artist (a link), the release (a link) and its year, and why it does not play. */
@Composable
private fun TrackDetails(state: PlayerState, track: PlayerTrack, nav: Navigator) {
    val release = track.release
    val artist = artistOf(track)
    val firstArtist = credits(artist).firstOrNull()
    Column(Modifier.fillMaxWidth()) {
        Text(
            track.title.ifEmpty { track.pcmId.take(12) },
            style = MaterialTheme.typography.headlineSmall,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (artist.isNotEmpty()) {
            Text(
                artist,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.primary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.clickable(enabled = firstArtist != null) {
                    firstArtist?.let { open(nav, Route.Artist(it)) }
                },
            )
        }
        if (release != null) {
            Row {
                Text(
                    release.title,
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false).clickable { open(nav, Route.Release(release.id)) },
                )
                release.year?.let {
                    Text(
                        " · $it",
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        state.error?.let {
            Spacer(Modifier.height(8.dp))
            Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
        }
    }
}

/** The track's artist, or its release's. */
internal fun artistOf(track: PlayerTrack): String = track.artist.ifEmpty { track.release?.artist.orEmpty() }

/** The artists a credit names ("A feat. B & C": A, B, C), split as the desktop app does. */
internal fun credits(s: String): List<String> =
    s.trim().takeIf { it.isNotEmpty() }?.split(CREDIT_JOINERS)?.map { it.trim() }?.filter { it.isNotEmpty() }.orEmpty()

private val CREDIT_JOINERS =
    Regex("""\s+(?:feat\.?|ft\.?|featuring|with|vs\.?|x)\s+|\s+&\s+|\s*,\s*|\s*;\s*|\s+and\s+""", RegexOption.IGNORE_CASE)

/** Closes the player and opens [route] (a release, an artist) in its place. */
private fun open(nav: Navigator, route: Route) {
    if (nav.top == Route.Player) nav.back()
    nav.navigate(route)
}

/** The position, over what has arrived (a track being fetched), with the times. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SeekBar(player: PlayerController) {
    val progress by player.progress.collectAsStateWithLifecycle()
    val state by player.state.collectAsStateWithLifecycle()
    // While the thumb is held, the slider shows where it is, not where playback is.
    var dragging by remember { mutableStateOf(false) }
    var dragValue by remember { mutableFloatStateOf(0f) }
    val duration = progress.durationMs.coerceAtLeast(0)
    val shown = if (dragging) dragValue else progress.positionMs.toFloat().coerceAtMost(duration.toFloat())
    val label = stringResource(R.string.player_seek)
    val active = MaterialTheme.colorScheme.primary
    val inactive = MaterialTheme.colorScheme.surfaceContainerHighest
    val arrivedColor = MaterialTheme.colorScheme.outlineVariant
    Column(Modifier.fillMaxWidth()) {
        val range = 0f..duration.toFloat().coerceAtLeast(1f)
        val slider = remember(range) { SliderState(value = shown.coerceIn(range), trackRange = range) }
        slider.value = shown.coerceIn(range)
        Slider(
            state = slider,
            onValueChange = {
                dragging = true
                dragValue = it
            },
            onValueChangeFinished = {
                player.seekTo(dragValue.toLong())
                dragging = false
            },
            enabled = duration > 0,
            modifier = Modifier.semantics { contentDescription = label },
            track = { s ->
                val at = s.coercedValueAsFraction
                Canvas(Modifier.fillMaxWidth().height(SEEK_TRACK_HEIGHT)) {
                    val r = CornerRadius(size.height / 2)
                    drawRoundRect(inactive, cornerRadius = r)
                    val arrived = progress.arrived.coerceIn(0f, 1f)
                    if (arrived > 0f) drawRoundRect(arrivedColor, size = Size(size.width * arrived, size.height), cornerRadius = r)
                    drawRoundRect(active, topLeft = Offset.Zero, size = Size(size.width * at, size.height), cornerRadius = r)
                }
            },
        )
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(
                formatTime(shown.toLong()),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                if (state.buffering) {
                    Text(
                        bufferingText(state),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            Text(
                if (duration > 0) formatTime(duration) else "",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

private val SEEK_TRACK_HEIGHT = 6.dp

/** Shuffle, previous, play or pause, next, repeat. */
@Composable
private fun Controls(state: PlayerState, player: PlayerController) {
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // Shuffle and repeat show they are on with a tonal circle behind the icon.
        val toggle = IconButtonDefaults.iconToggleButtonColors(
            contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            checkedContainerColor = MaterialTheme.colorScheme.secondaryContainer,
            checkedContentColor = MaterialTheme.colorScheme.onSecondaryContainer,
        )
        IconToggleButton(checked = state.shuffle, onCheckedChange = player::setShuffle, colors = toggle) {
            Icon(Icons.Filled.Shuffle, contentDescription = stringResource(R.string.player_shuffle))
        }
        BigIconButton(Icons.Filled.SkipPrevious, stringResource(R.string.player_previous), onClick = player::previous)
        FilledIconButton(
            onClick = player::toggle,
            modifier = Modifier.size(72.dp),
            colors = IconButtonDefaults.filledIconButtonColors(),
        ) {
            if (state.playing) {
                Icon(Icons.Filled.Pause, stringResource(R.string.player_pause), Modifier.size(36.dp))
            } else {
                Icon(Icons.Filled.PlayArrow, stringResource(R.string.player_play), Modifier.size(36.dp))
            }
        }
        BigIconButton(
            Icons.Filled.SkipNext,
            stringResource(R.string.player_next),
            enabled = state.hasNext,
            onClick = player::next,
        )
        val (icon, label) = when (state.repeat) {
            RepeatMode.Off -> Icons.Filled.Repeat to R.string.player_repeat_off
            RepeatMode.All -> Icons.Filled.Repeat to R.string.player_repeat_all
            RepeatMode.One -> Icons.Filled.RepeatOne to R.string.player_repeat_one
        }
        IconToggleButton(
            checked = state.repeat != RepeatMode.Off,
            onCheckedChange = { player.setRepeat(RepeatMode.entries[(state.repeat.ordinal + 1) % RepeatMode.entries.size]) },
            colors = toggle,
        ) {
            Icon(icon, contentDescription = stringResource(label))
        }
    }
}

@Composable
private fun BigIconButton(icon: ImageVector, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(56.dp)) {
        Icon(icon, contentDescription = label, modifier = Modifier.size(36.dp))
    }
}

/** The player's menu: the track's release and artist, its download. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PlayerMenu(track: PlayerTrack, nav: Navigator, onDismiss: () -> Unit) {
    val release = track.release
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 8.dp)) {
            val colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow)
            if (release != null) {
                MenuItem(Icons.Filled.Album, stringResource(R.string.player_open_release), colors) {
                    onDismiss()
                    open(nav, Route.Release(release.id))
                }
            }
            credits(artistOf(track)).firstOrNull()?.let { name ->
                MenuItem(Icons.Filled.Person, stringResource(R.string.player_open_artist), colors) {
                    onDismiss()
                    open(nav, Route.Artist(name))
                }
            }
            // As on the desktop: for a track not here. The download page takes a release (the track is chosen there).
            if (release != null && !track.held && !release.id.startsWith("local-")) {
                MenuItem(Icons.Filled.Download, stringResource(R.string.player_download_track), colors) {
                    onDismiss()
                    open(nav, Route.DownloadPage(release.id))
                }
            }
        }
    }
}

@Composable
private fun MenuItem(
    icon: ImageVector,
    label: String,
    colors: androidx.compose.material3.ListItemColors,
    onClick: () -> Unit,
) {
    ListItem(
        headlineContent = { Text(label) },
        leadingContent = { Icon(icon, contentDescription = null) },
        colors = colors,
        modifier = Modifier.clickable(onClick = onClick),
    )
}

/** `m:ss`, or `h:mm:ss` from an hour. */
internal fun formatTime(ms: Long): String {
    val s = (ms / 1000).coerceAtLeast(0)
    val h = s / 3600
    val m = (s % 3600) / 60
    val sec = s % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, sec) else "%d:%02d".format(m, sec)
}
