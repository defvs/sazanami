package io.github.defvs.sazanami.player

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DragHandle
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import io.github.defvs.sazanami.R
import kotlin.math.roundToInt

/** The queue's title, and Clear queue. */
@Composable
internal fun QueueHeader(player: PlayerController) {
    Row(
        Modifier
            .fillMaxWidth()
            .padding(start = 24.dp, end = 12.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(stringResource(R.string.player_queue), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
        TextButton(onClick = player::stop) { Text(stringResource(R.string.player_clear_queue)) }
    }
}

/**
 * The queue in play order (shuffled or not): the tracks played dimmed, the current one marked. A tap plays a track;
 * a long press on a track (or a drag of its handle) moves it, while the queue is not shuffled; the cross removes it.
 */
@Composable
internal fun QueueList(state: PlayerState, player: PlayerController, modifier: Modifier = Modifier) {
    val order = state.order.ifEmpty { state.queue.indices.toList() }
    val currentPos = order.indexOf(state.index).coerceAtLeast(0)
    val list = rememberLazyListState(initialFirstVisibleItemIndex = currentPos)
    LaunchedEffect(state.index) {
        if (currentPos !in list.layoutInfo.visibleItemsInfo.map { it.index }) list.animateScrollToItem(currentPos)
    }
    val rowPx = with(LocalDensity.current) { ROW_HEIGHT.toPx() }
    // The row being dragged (its place in the list), and how far.
    var dragged by remember { mutableIntStateOf(-1) }
    var dragBy by remember { mutableFloatStateOf(0f) }
    val canMove = !state.shuffle

    LazyColumn(modifier, state = list) {
        itemsIndexed(order, key = { _, i -> "${state.queue.getOrNull(i)?.pcmId}:$i" }) { pos, i ->
            val track = state.queue.getOrNull(i) ?: return@itemsIndexed
            val moving = pos == dragged
            val reorder = Modifier.pointerInput(canMove, pos, order.size) {
                if (!canMove) return@pointerInput
                detectDragGesturesAfterLongPress(
                    onDragStart = {
                        dragged = pos
                        dragBy = 0f
                    },
                    onDrag = { change, amount ->
                        change.consume()
                        dragBy += amount.y
                    },
                    onDragEnd = {
                        val to = (pos + (dragBy / rowPx).roundToInt()).coerceIn(0, order.lastIndex)
                        if (to != pos) player.move(order[pos], order[to])
                        dragged = -1
                        dragBy = 0f
                    },
                    onDragCancel = {
                        dragged = -1
                        dragBy = 0f
                    },
                )
            }
            QueueRow(
                track = track,
                current = i == state.index,
                played = pos < currentPos,
                canMove = canMove,
                onPlay = { player.skipTo(i) },
                onRemove = { player.removeAt(i) },
                modifier = Modifier
                    .then(reorder)
                    .zIndex(if (moving) 1f else 0f)
                    .graphicsLayer { translationY = if (moving) dragBy else 0f },
                lifted = moving,
            )
        }
    }
}

@Composable
private fun QueueRow(
    track: PlayerTrack,
    current: Boolean,
    played: Boolean,
    canMove: Boolean,
    onPlay: () -> Unit,
    onRemove: () -> Unit,
    modifier: Modifier,
    lifted: Boolean,
) {
    Surface(
        color = when {
            lifted -> MaterialTheme.colorScheme.surfaceContainerHighest
            current -> MaterialTheme.colorScheme.secondaryContainer
            else -> androidx.compose.ui.graphics.Color.Transparent
        },
        shadowElevation = if (lifted) 6.dp else 0.dp,
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .height(ROW_HEIGHT)
                .clickable(onClick = onPlay)
                .padding(start = 16.dp, end = 4.dp)
                .alpha(if (played && !current) 0.6f else 1f),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(contentAlignment = Alignment.Center) {
                TrackCover(track.thumb ?: track.cover, size = 44.dp, shape = RoundedCornerShape(6.dp))
                if (current) {
                    Surface(
                        color = MaterialTheme.colorScheme.scrim.copy(alpha = 0.45f),
                        shape = RoundedCornerShape(6.dp),
                        modifier = Modifier.size(44.dp),
                    ) {
                        Icon(
                            Icons.Filled.GraphicEq,
                            contentDescription = stringResource(R.string.player_now_playing),
                            tint = androidx.compose.ui.graphics.Color.White,
                            modifier = Modifier.padding(10.dp),
                        )
                    }
                }
            }
            Spacer(Modifier.width(12.dp))
            androidx.compose.foundation.layout.Column(Modifier.weight(1f)) {
                Text(
                    track.title.ifEmpty { track.pcmId.take(12) },
                    style = MaterialTheme.typography.bodyLarge,
                    color = if (current) MaterialTheme.colorScheme.onSecondaryContainer else MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    listOfNotNull(track.artist.ifEmpty { null }, track.seconds?.let { formatTime((it * 1000).toLong()) })
                        .joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (!current) {
                IconButton(onClick = onRemove) {
                    Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.player_remove))
                }
            }
            if (canMove) {
                Icon(
                    Icons.Filled.DragHandle,
                    contentDescription = stringResource(R.string.player_drag),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 12.dp),
                )
            }
        }
    }
}

private val ROW_HEIGHT = 64.dp
