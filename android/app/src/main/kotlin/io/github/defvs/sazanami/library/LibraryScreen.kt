package io.github.defvs.sazanami.library

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.NodeStatus
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.core.findActivity
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.nav.LibraryMenu
import io.github.defvs.sazanami.nav.MenuContext
import io.github.defvs.sazanami.nav.Navigator
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

/**
 * The Library tab (placeholder): its top bar with the Library menu ([LibraryMenu]), and the node's state while the
 * library itself is not built.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibraryScreen(nav: Navigator) {
    val services = LocalAppServices.current
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val activity = LocalContext.current.findActivity()
    var menu by remember { mutableStateOf(false) }
    val state by services.node.state.collectAsStateWithLifecycle()
    var status by remember { mutableStateOf<NodeStatus?>(null) }
    LaunchedEffect(state) {
        while (isActive && state is NodeState.Running) {
            status = services.api.status().getOrNull()
            delay(5_000)
        }
    }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.tab_library)) },
                actions = {
                    Box {
                        IconButton(onClick = { menu = true }) {
                            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.menu_more))
                        }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            val ctx = MenuContext(nav, services, scope, snackbar, activity)
                            LibraryMenu.entries.forEach { e ->
                                DropdownMenuItem(
                                    text = { Text(stringResource(e.label)) },
                                    onClick = {
                                        menu = false
                                        e.onClick(ctx)
                                    },
                                )
                            }
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding)) {
            item {
                val failed = state as? NodeState.Failed
                ListItem(
                    overlineContent = { Text("Node") },
                    supportingContent = failed?.let { f -> { Text(f.message) } },
                    trailingContent = failed?.let {
                        { TextButton(onClick = { services.node.start() }) { Text(stringResource(R.string.node_retry)) } }
                    },
                ) { Text(state.label()) }
            }
            status?.let { s ->
                item {
                    ListItem(
                        overlineContent = { Text("Identity") },
                        supportingContent = { Text(s.identity, maxLines = 1, overflow = TextOverflow.MiddleEllipsis) },
                    ) { Text(s.name ?: s.fp ?: s.identity) }
                }
                item {
                    ListItem(overlineContent = { Text("Peers") }) { Text((s.net?.connected ?: 0).toString()) }
                }
            }
        }
    }
}

@Composable
private fun NodeState.label(): String = when (this) {
    is NodeState.NoNode -> "No identity"
    is NodeState.Stopped -> "Stopped"
    is NodeState.Starting -> stringResource(R.string.node_starting)
    is NodeState.Running -> "Running"
    is NodeState.Stopping -> "Stopping"
    is NodeState.Failed -> stringResource(R.string.node_failed)
}
