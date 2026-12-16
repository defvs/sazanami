package io.github.defvs.sazanami.library

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.LibraryMusic
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.adaptive.ExperimentalMaterial3AdaptiveApi
import androidx.compose.material3.adaptive.navigation.BackNavigationBehavior
import androidx.compose.material3.adaptive.navigation3.ListDetailSceneStrategy
import androidx.compose.material3.adaptive.navigation3.rememberListDetailSceneStrategy
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.navigation3.runtime.NavEntry
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.scene.Scene
import androidx.navigation3.scene.SceneStrategy
import androidx.navigation3.scene.SceneStrategyScope

/** The metadata key that marks the library's own entries ("list" or "detail"). */
private const val LIB_PANE = "szn.library.pane"

private const val SCENE = "library"

/**
 * The Library list's entry metadata: the list pane of a list-detail layout on wide screens, an empty pane beside it
 * until something is opened.
 */
@OptIn(ExperimentalMaterial3AdaptiveApi::class)
fun libraryListPane(): Map<String, Any> =
    ListDetailSceneStrategy.listPane(SCENE) { EmptyDetail() } + (LIB_PANE to "list")

/** A release's, an artist's or a user's page: the detail pane beside the Library list on wide screens. */
@OptIn(ExperimentalMaterial3AdaptiveApi::class)
fun libraryDetailPane(): Map<String, Any> = ListDetailSceneStrategy.detailPane(SCENE) + (LIB_PANE to "detail")

@Composable
private fun EmptyDetail() {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Icon(
            Icons.Outlined.LibraryMusic,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.outlineVariant,
            modifier = Modifier.size(96.dp),
        )
    }
}

/**
 * The Library's list-detail layout: only when the Library list itself is under the pages on screen (the Library tab),
 * never for a library page opened over another tab's screens.
 */
private class LibraryScenes(private val inner: SceneStrategy<NavKey>) : SceneStrategy<NavKey> {
    override fun SceneStrategyScope<NavKey>.calculateScene(entries: List<NavEntry<NavKey>>): Scene<NavKey>? {
        var i = entries.lastIndex
        while (i >= 0 && entries[i].metadata[LIB_PANE] == "detail") i--
        if (i < 0 || entries[i].metadata[LIB_PANE] != "list") return null
        return with(inner) { calculateScene(entries) }
    }
}

/**
 * The library's scene strategy for the app shell (before the dialogs). Back pops one page, as on a phone: the default
 * (pop until the panes change) found no change between the list beside a page and the list beside its empty pane, so
 * Back left the app.
 */
@OptIn(ExperimentalMaterial3AdaptiveApi::class, ExperimentalMaterial3Api::class)
@Composable
fun rememberLibraryScenes(): SceneStrategy<NavKey> {
    val inner = rememberListDetailSceneStrategy<NavKey>(backNavigationBehavior = BackNavigationBehavior.PopLatest)
    return remember(inner) { LibraryScenes(inner) }
}
