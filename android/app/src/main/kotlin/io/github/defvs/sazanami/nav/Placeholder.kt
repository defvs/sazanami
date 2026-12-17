package io.github.defvs.sazanami.nav

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.R

/**
 * A screen not built yet: a top bar with [title] (and Back when there is somewhere to go back to), the route's
 * arguments as [details], and [content] for links to the screens it leads to. Owners replace it with the real
 * screen.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PlaceholderScreen(
    title: String,
    nav: Navigator,
    details: List<Pair<String, String>> = emptyList(),
    actions: @Composable () -> Unit = {},
    content: @Composable ColumnScope.() -> Unit = {},
) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title) },
                navigationIcon = {
                    if (LocalCanPop.current) {
                        IconButton(onClick = { nav.back() }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    }
                },
                actions = { actions() },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            details.forEach { (k, v) ->
                ListItem(overlineContent = { Text(k) }) { Text(v, style = MaterialTheme.typography.bodyLarge) }
            }
            content()
        }
    }
}

/** A link from a placeholder to another screen. */
@Composable
fun PlaceholderLink(label: String, onClick: () -> Unit) {
    ListItem(onClick = onClick) { Text(label) }
}

/** A route no area registered: shown rather than crashing. */
@Composable
internal fun UnknownRoute(key: NavKey, nav: Navigator) {
    PlaceholderScreen(title = key::class.simpleName ?: "?", nav = nav, details = listOf("route" to key.toString()))
}
