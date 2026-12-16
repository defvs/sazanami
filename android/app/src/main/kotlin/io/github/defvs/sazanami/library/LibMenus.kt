package io.github.defvs.sazanami.library

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.PlaylistAdd
import androidx.compose.material.icons.automirrored.filled.PlaylistPlay
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Draw
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.QueuePlayNext
import androidx.compose.material.icons.filled.VerifiedUser
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.clickable
import io.github.defvs.sazanami.R
import kotlinx.coroutines.launch

/** What a menu shows: a release (long press on a tile) or a track (long press on a row, with its list). */
sealed interface LibMenu {
    data class ForRelease(val r: ReleaseRow) : LibMenu
    data class ForTrack(val t: TrackRow, val list: List<TrackRow>, val page: ReleasePage? = null) : LibMenu
}

/** A menu's entry. */
private class Entry(val icon: ImageVector, val label: String, val enabled: Boolean = true, val action: () -> Unit)

/** The release or track menu as a bottom sheet, with what it is about at its top. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibMenuSheet(menu: LibMenu, actions: LibActions, onDismiss: () -> Unit) {
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    fun close(then: () -> Unit) {
        scope.launch { state.hide() }.invokeOnCompletion {
            onDismiss()
            then()
        }
    }
    val entries = mutableListOf<Entry?>()
    when (menu) {
        is LibMenu.ForRelease -> {
            val r = menu.r
            entries += Entry(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.lib_open)) { actions.openRelease(r.id) }
            entries += Entry(Icons.Filled.PlayArrow, stringResource(R.string.lib_play)) { actions.playRelease(r.id) }
            entries += Entry(Icons.Filled.QueuePlayNext, stringResource(R.string.lib_play_next)) { actions.queueRelease(r.id, next = true) }
            entries += Entry(Icons.AutoMirrored.Filled.PlaylistAdd, stringResource(R.string.lib_add_to_queue)) {
                actions.queueRelease(r.id, next = false)
            }
            entries += null
            when (r.cls) {
                "local" -> entries += Entry(Icons.Filled.Draw, stringResource(R.string.lib_sign), r.path != null) {
                    actions.sign(r.path.orEmpty(), r.title)
                }
                "own" -> entries += Entry(Icons.Filled.Edit, stringResource(R.string.lib_edit), r.record != null) {
                    actions.edit(r.record.orEmpty(), r.title)
                }
                else -> entries += Entry(Icons.Filled.Download, stringResource(R.string.lib_download), r.cls == "net") {
                    actions.download(r.id)
                }
            }
            ArtistEntries(r.credits.ifEmpty { listOf(r.artist).filter { it.isNotBlank() } }, actions, entries)
            r.signer?.let { s ->
                entries += Entry(Icons.Filled.VerifiedUser, stringResource(R.string.lib_open_signer)) { actions.openUser(s.key) }
            }
        }
        is LibMenu.ForTrack -> {
            val t = menu.t
            entries += Entry(Icons.Filled.PlayArrow, stringResource(R.string.lib_play)) {
                actions.play(menu.list, menu.list.indexOfFirst { it.key == t.key }.coerceAtLeast(0), menu.page)
            }
            entries += Entry(Icons.AutoMirrored.Filled.PlaylistPlay, stringResource(R.string.lib_play_release), t.release.id.isNotEmpty()) {
                val page = menu.page
                if (page == null) {
                    actions.playRelease(t.release.id, t.pcmId)
                } else {
                    val all = page.allTracks
                    actions.play(all, all.indexOfFirst { it.pcmId == t.pcmId }.coerceAtLeast(0), page)
                }
            }
            entries += Entry(Icons.Filled.QueuePlayNext, stringResource(R.string.lib_play_next)) { actions.queue(listOf(t), next = true, menu.page) }
            entries += Entry(Icons.AutoMirrored.Filled.PlaylistAdd, stringResource(R.string.lib_add_to_queue)) {
                actions.queue(listOf(t), next = false, menu.page)
            }
            entries += null
            entries += Entry(Icons.Filled.Download, stringResource(R.string.lib_download_track), !t.held && t.release.id.isNotEmpty()) {
                actions.downloadTracks(listOf(t))
            }
            entries += Entry(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.lib_open_release), t.release.id.isNotEmpty()) {
                actions.openRelease(t.release.id)
            }
            ArtistEntries(t.credits.ifEmpty { listOf(t.artist).filter { it.isNotBlank() } }, actions, entries)
        }
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = state) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 8.dp)) {
            when (menu) {
                is LibMenu.ForRelease -> ListItem(
                    leadingContent = {
                        Cover(menu.r.thumb, menu.r.title, menu.r.cls, menu.r.groups, Modifier.size(48.dp), mark = false, corner = 4.dp, letterSize = 20)
                    },
                    headlineContent = { Text(menu.r.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    supportingContent = {
                        Text(
                            listOfNotNull(menu.r.artist.ifEmpty { null }, menu.r.year?.toString()).joinToString(" · "),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    },
                    colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                )
                is LibMenu.ForTrack -> ListItem(
                    leadingContent = {
                        Cover(menu.t.thumb, menu.t.release.title, menu.t.cls, menu.t.groups, Modifier.size(48.dp), mark = false, corner = 4.dp, letterSize = 20)
                    },
                    headlineContent = { Text(menu.t.title.orEmpty(), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    supportingContent = {
                        Text(
                            listOfNotNull(menu.t.artist.ifEmpty { null }, menu.t.release.title.ifEmpty { null }, menu.t.release.year?.toString())
                                .joinToString(" · "),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    },
                    colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                )
            }
            HorizontalDivider()
            for (e in entries) {
                if (e == null) {
                    HorizontalDivider(Modifier.padding(vertical = 4.dp))
                    continue
                }
                val color = if (e.enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurface.copy(alpha = 0.38f)
                ListItem(
                    leadingContent = { Icon(e.icon, null, tint = color) },
                    headlineContent = { Text(e.label, color = color) },
                    colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                    modifier = Modifier.clickable(enabled = e.enabled) { close(e.action) },
                )
            }
        }
    }
}

/** "Open artist" for one credited artist; "Open <name>" for each of several. */
@Composable
private fun ArtistEntries(names: List<String>, actions: LibActions, into: MutableList<Entry?>) {
    if (names.size <= 1) {
        into += Entry(Icons.Filled.Person, stringResource(R.string.lib_open_artist), names.isNotEmpty()) {
            names.firstOrNull()?.let { actions.openArtist(it) }
        }
    } else {
        for (n in names) into += Entry(Icons.Filled.Person, stringResource(R.string.lib_open_named, n)) { actions.openArtist(n) }
    }
}
