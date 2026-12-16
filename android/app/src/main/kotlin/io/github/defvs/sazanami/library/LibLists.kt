package io.github.defvs.sazanami.library

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TriStateCheckbox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.unit.dp
import io.github.defvs.sazanami.R

/** Tracks picked in a list to play or download them (tracks held here are not picked), by row key. */
class TrackPicks {
    val picked = mutableStateMapOf<String, TrackRow>()
    var on by mutableStateOf(false)
        private set

    val size: Int get() = picked.size

    operator fun contains(t: TrackRow): Boolean = t.key in picked

    /** Starts picking, with [first] picked. */
    fun start(first: TrackRow?) {
        on = true
        first?.let { if (!it.held) picked[it.key] = it }
    }

    fun toggle(t: TrackRow) {
        if (t.held) return
        if (picked.remove(t.key) == null) picked[t.key] = t
    }

    /** Picks every track of [list] that can be (or none). */
    fun all(list: List<TrackRow>, on: Boolean) {
        if (on) list.filter { !it.held }.forEach { picked[it.key] = it } else picked.clear()
    }

    fun end() {
        on = false
        picked.clear()
    }

    /** The picked tracks in [list]'s order. */
    fun inOrder(list: List<TrackRow>): List<TrackRow> = list.filter { it.key in picked }
}

/** The bar while picking tracks: Cancel, All, Play, Download N tracks… */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TracksPickBar(
    picked: Int,
    pickable: Int,
    onAll: (Boolean) -> Unit,
    onCancel: () -> Unit,
    onPlay: () -> Unit,
    onDownload: () -> Unit,
) {
    val all = when {
        picked == 0 -> ToggleableState.Off
        picked >= pickable -> ToggleableState.On
        else -> ToggleableState.Indeterminate
    }
    TopAppBar(
        navigationIcon = {
            IconButton(onClick = onCancel) {
                Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.lib_cancel))
            }
        },
        title = {
            Row(
                Modifier.clip(RoundedCornerShape(20.dp)).clickable { onAll(all != ToggleableState.On) }.padding(end = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TriStateCheckbox(state = all, onClick = { onAll(all != ToggleableState.On) })
                Text(stringResource(R.string.lib_all), style = MaterialTheme.typography.titleMedium)
            }
        },
        actions = {
            IconButton(onClick = onPlay, enabled = picked > 0) {
                Icon(Icons.Filled.PlayArrow, contentDescription = stringResource(R.string.lib_play))
            }
            Button(onClick = onDownload, enabled = picked > 0, modifier = Modifier.padding(end = 8.dp)) {
                Text(
                    if (picked > 0) pluralStringResource(R.plurals.lib_download_n, picked, picked)
                    else stringResource(R.string.lib_download),
                )
            }
        },
    )
}

/** A spinner while the next page loads, or the error that stopped it, across a grid's width. */
fun LazyGridScope.pagerTail(p: Pager<*>) {
    if (p.loading && p.items.isNotEmpty()) {
        item(span = { GridItemSpan(maxLineSpan) }, key = "more") {
            Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(24.dp))
            }
        }
    }
    p.error?.let { e ->
        if (p.items.isNotEmpty()) item(span = { GridItemSpan(maxLineSpan) }, key = "error") { ListMessage(e, error = true) }
    }
}

/** Calls [load] when the end of a grid comes within [ahead] items of the screen (again as items are added). */
@Composable
fun LoadOnScroll(state: LazyGridState, ahead: Int, key: Any?, load: suspend () -> Unit) {
    val latest by rememberUpdatedState(load)
    LaunchedEffect(state, key) {
        snapshotFlow {
            val info = state.layoutInfo
            val last = info.visibleItemsInfo.lastOrNull()?.index ?: 0
            (last >= info.totalItemsCount - ahead) to info.totalItemsCount
        }.collect { (near, _) -> if (near) latest() }
    }
}
