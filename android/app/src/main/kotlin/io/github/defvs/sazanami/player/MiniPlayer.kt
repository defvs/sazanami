package io.github.defvs.sazanami.player

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.compose.SubcomposeAsyncImage
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiImage
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route

/**
 * The mini player: the shell shows it above the navigation bar (below the content on tablets) on every screen but
 * full-screen ones. Nothing while nothing plays. Tapping it opens [io.github.defvs.sazanami.nav.Route.Player].
 *
 * The player's messages ("No tracks.") show in a snackbar above it.
 */
@Composable
fun MiniPlayer(nav: Navigator, modifier: Modifier = Modifier) {
    val player = LocalAppServices.current.player
    val state by player.state.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(player) {
        player.messages.collect { snackbar.showSnackbar(it) }
    }
    Column(modifier.fillMaxWidth()) {
        SnackbarHost(snackbar)
        AnimatedVisibility(visible = state.active, enter = expandVertically(), exit = shrinkVertically()) {
            MiniPlayerBar(state, player, onOpen = { nav.navigate(Route.Player) })
        }
    }
}

@Composable
private fun MiniPlayerBar(state: PlayerState, player: PlayerController, onOpen: () -> Unit) {
    val track = state.current ?: return
    val progress by player.progress.collectAsStateWithLifecycle()
    val openLabel = stringResource(R.string.player_open)
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier.fillMaxWidth(),
    ) {
        // The bottom inset is the system bar's when the navigation is a rail (tablets); the bottom navigation bar
        // takes it on phones.
        Column(
            Modifier.windowInsetsPadding(
                WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom),
            ),
        ) {
            // The position, a thin line along the top.
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(2.dp)
                    .background(MaterialTheme.colorScheme.surfaceVariant),
            ) {
                Box(
                    Modifier
                        .fillMaxWidth(progress.fraction)
                        .height(2.dp)
                        .background(MaterialTheme.colorScheme.primary),
                )
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(64.dp)
                    .clickable(onClick = onOpen)
                    .semantics { contentDescription = openLabel }
                    .padding(start = 12.dp, end = 4.dp),
            ) {
                TrackCover(track.thumb ?: track.cover, size = 44.dp, shape = RoundedCornerShape(6.dp))
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(
                        track.title.ifEmpty { track.pcmId.take(12) },
                        style = MaterialTheme.typography.titleSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    val (line, color) = when {
                        state.error != null -> state.error to MaterialTheme.colorScheme.error
                        state.buffering -> bufferingText(state) to
                            MaterialTheme.colorScheme.onSurfaceVariant
                        else -> artistOf(track) to MaterialTheme.colorScheme.onSurfaceVariant
                    }
                    Text(
                        line,
                        style = MaterialTheme.typography.bodySmall,
                        color = color,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                IconButton(onClick = player::previous) {
                    Icon(Icons.Filled.SkipPrevious, contentDescription = stringResource(R.string.player_previous))
                }
                PlayPauseIcon(state, player)
                IconButton(onClick = player::next, enabled = state.hasNext) {
                    Icon(Icons.Filled.SkipNext, contentDescription = stringResource(R.string.player_next))
                }
            }
        }
    }
}

/** Play or pause as an icon button (the mini player's). */
@Composable
private fun PlayPauseIcon(state: PlayerState, player: PlayerController) {
    IconButton(onClick = player::toggle) {
        if (state.playing) {
            Icon(Icons.Filled.Pause, contentDescription = stringResource(R.string.player_pause))
        } else {
            Icon(Icons.Filled.PlayArrow, contentDescription = stringResource(R.string.player_play))
        }
    }
}

/**
 * A track's cover ([hash]: a picture blob), [fallback] (the thumbnail) while it loads or when it cannot, or a note
 * on a plain tile while there is none.
 */
@Composable
internal fun TrackCover(hash: String?, size: Dp?, shape: Shape, modifier: Modifier = Modifier, fallback: String? = null) {
    val box = (if (size != null) modifier.size(size) else modifier).clip(shape)
    val placeholder = @Composable {
        Box(
            Modifier
                .fillMaxSize()
                .background(MaterialTheme.colorScheme.surfaceVariant),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Filled.MusicNote,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.fillMaxSize(0.4f),
            )
        }
    }
    val instead = @Composable {
        if (fallback != null && fallback != hash) {
            SubcomposeAsyncImage(
                model = ApiImage(fallback),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                loading = { placeholder() },
                error = { placeholder() },
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            placeholder()
        }
    }
    if (hash == null) {
        Box(box) { instead() }
    } else {
        SubcomposeAsyncImage(
            model = ApiImage(hash),
            contentDescription = null,
            contentScale = ContentScale.Crop,
            loading = { instead() },
            error = { instead() },
            modifier = box.background(Color.Transparent),
        )
    }
}

/** What the player says while it waits for audio: Wi-Fi, for a track from peers while the node holds downloads. */
@Composable
internal fun bufferingText(state: PlayerState): String {
    val platform = LocalAppServices.current.platform
    val t by platform.transfers.state.collectAsStateWithLifecycle()
    val reported by platform.network.view.collectAsStateWithLifecycle()
    val wifi = state.current?.held == false && (t.network ?: reported)?.downloadsHeld == true
    return stringResource(if (wifi) R.string.plat_wait_metered else R.string.player_buffering)
}
