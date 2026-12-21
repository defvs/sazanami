package io.github.defvs.sazanami.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.TrendingDown
import androidx.compose.material.icons.automirrored.filled.TrendingUp
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Block
import androidx.compose.material.icons.filled.DragHandle
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PersonAdd
import androidx.compose.material.icons.filled.PersonRemove
import androidx.compose.material.icons.filled.RemoveModerator
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlin.math.roundToInt

/**
 * Settings, Following and trusts: follow, trust or block by link or key; the followed keys in their priority order
 * (drag, or Up and Down), their limits; the trusted and blocked keys. Trusts and blocks are those of the identity
 * acted as ([asKey]; the main one by default, another one picked in the top bar).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FollowsPane(nav: Navigator, prefill: String = "", focus: Boolean = false) {
    val api = LocalAppServices.current.api
    val scope = rememberCoroutineScope()
    val identities = rememberPolled(everyMs = 0) { api.get<IdentitiesAnswer>("/api/identities") }
    val active = identities.value?.identities.orEmpty().filter { it.state == "active" }
    var asKey by rememberSaveable { mutableStateOf<String?>(null) }
    val follows = rememberPolled(asKey, everyMs = 5000) { Follows.list(api, asKey) }
    var text by rememberSaveable { mutableStateOf(prefill) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var sheet by rememberOpen<Pair<String, UserRow>>()
    var unfollowing by rememberOpen<UserRow>()
    var blocking by rememberOpen<String>()
    var asMenu by remember { mutableStateOf(false) }
    val focusRequester = remember { FocusRequester() }
    LaunchedEffect(focus) {
        if (focus) {
            try {
                focusRequester.requestFocus()
            } catch (_: IllegalStateException) {
                // The field is not on screen yet.
            }
        }
    }

    val f = follows.value
    val own = f?.own
    val names = remember(f, identities.value) {
        val all = f?.let { it.following + it.trusted + it.blocked }.orEmpty()
        val locals = identities.value?.identities.orEmpty()
        val name: (String) -> String? = { k ->
            if (k == own?.key) {
                null
            } else {
                locals.firstOrNull { it.key == k }?.display ?: all.firstOrNull { it.key == k }?.display ?: (k.take(16) + "…")
            }
        }
        name
    }
    val you = stringResource(R.string.set_you)
    fun byText(keys: List<String>?) = keys.orEmpty().joinToString(", ") { names(it) ?: you }

    suspend fun act(path: String, key: String, done: () -> Unit = {}) {
        busy = true
        val r = if (path == "/api/follow") {
            api.post<JsonObject, FollowBody>(path, FollowBody(key))
        } else {
            api.post<JsonObject, KeyBody>(path, KeyBody(key, asKey))
        }
        busy = false
        when (r) {
            is ApiResult.Ok -> {
                error = null
                done()
            }
            is ApiResult.Failure -> error = r.message
        }
        follows.reload()
    }

    suspend fun limit(key: String, how: String) {
        val r = api.post<JsonObject, FollowBody>("/api/limit", FollowBody(key, how))
        error = (r as? ApiResult.Failure)?.message
        follows.reload()
    }

    suspend fun order(keys: List<String>) {
        val r = api.post<JsonObject, OrderBody>("/api/follows/order", OrderBody(keys))
        if (r is ApiResult.Failure) error = r.message
        follows.reload()
    }

    Scaffold(topBar = {
        SznTopBar(
            stringResource(R.string.set_follows),
            nav,
            subtitle = if (active.size > 1) {
                stringResource(R.string.set_as_x, active.firstOrNull { it.key == (asKey ?: own?.key) }?.display ?: "")
            } else {
                null
            },
        ) {
            if (active.size > 1) {
                Box {
                    TextButton(onClick = { asMenu = true }) { Text(stringResource(R.string.set_act_as)) }
                    DropdownMenu(expanded = asMenu, onDismissRequest = { asMenu = false }) {
                        active.forEach { i ->
                            DropdownMenuItem(
                                text = { Text(i.display) },
                                onClick = {
                                    asMenu = false
                                    asKey = if (i.main) null else i.key
                                },
                            )
                        }
                    }
                }
            }
        }
    }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = text,
                    onValueChange = {
                        text = it
                        error = null
                    },
                    label = { Text(stringResource(R.string.set_follow_hint)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go, autoCorrectEnabled = false),
                    keyboardActions = KeyboardActions(onGo = {
                        if (text.isNotBlank()) scope.launch { act("/api/follow", text.trim()) { text = "" } }
                    }),
                    modifier = Modifier
                        .fillMaxWidth()
                        .focusRequester(focusRequester),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val ok = text.isNotBlank() && !busy
                    FilledTonalButton(onClick = { scope.launch { act("/api/follow", text.trim()) { text = "" } } }, enabled = ok) {
                        Text(stringResource(R.string.set_follow))
                    }
                    OutlinedButton(onClick = { scope.launch { act("/api/trust", text.trim()) { text = "" } } }, enabled = ok) {
                        Text(stringResource(R.string.set_trust))
                    }
                    OutlinedButton(onClick = { scope.launch { act("/api/block", text.trim()) { text = "" } } }, enabled = ok) {
                        Text(stringResource(R.string.set_block))
                    }
                }
                ErrorLine(error)
                ErrorLine(follows.failure?.message)
            }

            if (f == null) return@Column
            SectionHeader(stringResource(R.string.set_followed))
            ReorderableFollowed(
                rows = f.following,
                onOrder = { keys -> scope.launch { order(keys) } },
                onOpen = { u -> nav.navigate(Route.User(u.key)) },
                onMenu = { u -> sheet = "followed" to u },
            )

            if (f.trusted.isNotEmpty()) {
                SectionHeader(stringResource(R.string.set_trusted))
                f.trusted.forEach { u ->
                    UserListItem(
                        u = u,
                        supporting = listOfNotNull(
                            stringResource(R.string.set_trusted_by_x, byText(u.by)),
                            u.quota?.let { stringResource(R.string.set_feed_x, it.text()) },
                        ).joinToString(" · "),
                        onOpen = { nav.navigate(Route.User(u.key)) },
                        onMenu = { sheet = "trusted" to u },
                    )
                }
            }
            if (f.blocked.isNotEmpty()) {
                SectionHeader(stringResource(R.string.set_blocked))
                f.blocked.forEach { u ->
                    val mine = own?.blocks?.any { it.key == u.key } == true
                    UserListItem(
                        u = u,
                        supporting = stringResource(R.string.set_blocked_by_x, byText(u.by)) + "\n" + u.key.take(24) + "…",
                        onOpen = { nav.navigate(Route.User(u.key)) },
                        trailing = if (mine) {
                            { TextButton(onClick = { scope.launch { act("/api/unblock", u.key) } }) { Text(stringResource(R.string.set_unblock)) } }
                        } else {
                            null
                        },
                    )
                }
            }
            if (f.following.isEmpty() && f.trusted.isEmpty() && f.blocked.isEmpty()) {
                NoteLine(stringResource(R.string.set_follows_empty), Modifier.padding(16.dp))
            }
        }
    }

    sheet?.let { (kind, u) ->
        ModalBottomSheet(onDismissRequest = { sheet = null }) {
            Text(u.display, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp))
            val close = { sheet = null }
            if (kind == "followed") {
                val keys = f?.following.orEmpty().map { it.key }
                val i = keys.indexOf(u.key)
                SheetItem(Icons.Filled.ArrowUpward, stringResource(R.string.set_up), enabled = i > 0) {
                    close()
                    scope.launch { order(keys.toMutableList().apply { add(i - 1, removeAt(i)) }) }
                }
                SheetItem(Icons.Filled.ArrowDownward, stringResource(R.string.set_down), enabled = i in 0 until keys.size - 1) {
                    close()
                    scope.launch { order(keys.toMutableList().apply { add(i + 1, removeAt(i)) }) }
                }
                SheetItem(Icons.AutoMirrored.Filled.TrendingUp, stringResource(R.string.set_raise_limit)) {
                    close()
                    scope.launch { limit(u.key, "double") }
                }
                SheetItem(Icons.AutoMirrored.Filled.TrendingDown, stringResource(R.string.set_default_limit), enabled = u.quota?.custom == true) {
                    close()
                    scope.launch { limit(u.key, "default") }
                }
                SheetItem(Icons.Filled.PersonRemove, stringResource(R.string.set_unfollow)) {
                    close()
                    unfollowing = u
                }
            } else {
                val followed = f?.following.orEmpty().any { it.key == u.key }
                val trusts = own?.trusts?.any { it.key == u.key } == true
                SheetItem(Icons.Filled.PersonAdd, stringResource(R.string.set_follow), enabled = !followed) {
                    close()
                    scope.launch { act("/api/follow", u.key) }
                }
                SheetItem(Icons.Filled.RemoveModerator, stringResource(R.string.set_stop_trusting), enabled = trusts) {
                    close()
                    scope.launch { act("/api/untrust", u.key) }
                }
                SheetItem(Icons.Filled.Block, stringResource(R.string.set_block)) {
                    close()
                    blocking = u.key
                }
            }
            Box(Modifier.padding(bottom = 16.dp))
        }
    }

    unfollowing?.let { u ->
        ConfirmDialog(
            title = stringResource(R.string.set_unfollow_q, u.display),
            confirm = stringResource(R.string.set_unfollow),
            onDismiss = { unfollowing = null },
            onConfirm = { scope.launch { act("/api/unfollow", u.key) } },
        )
    }
    blocking?.let { k ->
        val name = f?.trusted?.firstOrNull { it.key == k }?.display ?: k.take(16)
        ConfirmDialog(
            title = stringResource(R.string.set_block_q, name),
            confirm = stringResource(R.string.set_block),
            onDismiss = { blocking = null },
            onConfirm = { scope.launch { act("/api/block", k) } },
        )
    }
}

@Composable
private fun SheetItem(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    ListItem(
        leadingContent = { Icon(icon, null) },
        colors = sheetItemColors(enabled),
        modifier = Modifier.clickable(enabled = enabled, onClick = onClick),
    ) { Text(label) }
}

/** A user in a list: picture, name, a supporting line, and a menu. */
@Composable
private fun UserListItem(
    u: UserRow,
    supporting: String,
    onOpen: () -> Unit,
    onMenu: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    ListItem(
        supportingContent = { Text(supporting) },
        leadingContent = { Avatar(u.avatar, u.name.orEmpty(), u.key) },
        trailingContent = trailing ?: onMenu?.let {
            { IconButton(onClick = it) { Icon(Icons.Filled.MoreVert, stringResource(R.string.set_more)) } }
        },
        modifier = Modifier.clickable(onClick = onOpen),
    ) { Text(u.display, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

/**
 * The followed keys in their priority order: a long press on a row's handle drags it to a new place (sent as the
 * new order when it is dropped).
 */
@Composable
internal fun ReorderableFollowed(
    rows: List<UserRow>,
    onOrder: (List<String>) -> Unit,
    onOpen: (UserRow) -> Unit,
    onMenu: (UserRow) -> Unit,
) {
    var dragging by remember { mutableStateOf<String?>(null) }
    var offset by remember { mutableFloatStateOf(0f) }
    var rowHeight by remember { mutableIntStateOf(1) }
    // The order on screen, from the list as read last. The drag gestures start once per row and live on: they
    // move the order through [live], never a copy from an earlier list.
    val order = remember(rows) { mutableStateOf(rows) }
    val shown by order
    val live by rememberUpdatedState(order)
    val latestRows by rememberUpdatedState(rows)
    val latestOrder by rememberUpdatedState(onOrder)
    val raised = stringResource(R.string.set_raised_limit)
    Column {
        shown.forEachIndexed { index, u ->
            key(u.key) {
                val isDragged = dragging == u.key
                val facts = if (u.reach == "relay_only") {
                    null
                } else {
                    listOfNotNull(
                        stringResource(R.string.set_records_n, Fmt.count(u.records)),
                        u.quota?.let { stringResource(R.string.set_feed_x, it.text()) },
                        raised.takeIf { u.quota?.custom == true },
                    ).joinToString(" · ")
                }
                ListItem(
                    supportingContent = {
                        if (facts == null) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Icon(Icons.Filled.Warning, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.error)
                                Text(stringResource(R.string.set_blocked_by_nat), Modifier.padding(start = 4.dp), color = MaterialTheme.colorScheme.error)
                            }
                        } else {
                            Text(facts)
                        }
                    },
                    leadingContent = {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Icon(
                                Icons.Filled.DragHandle,
                                contentDescription = stringResource(R.string.set_drag),
                                modifier = Modifier.pointerInput(u.key) {
                                    detectDragGesturesAfterLongPress(
                                        onDragStart = {
                                            dragging = u.key
                                            offset = 0f
                                        },
                                        onDragEnd = {
                                            val before = latestRows.map { it.key }
                                            val after = live.value.map { it.key }
                                            dragging = null
                                            offset = 0f
                                            if (before != after) latestOrder(after)
                                        },
                                        onDragCancel = {
                                            dragging = null
                                            offset = 0f
                                            live.value = latestRows
                                        },
                                        onDrag = { change, amount ->
                                            change.consume()
                                            offset += amount.y
                                            val now = live.value
                                            val i = now.indexOfFirst { it.key == u.key }
                                            val steps = (offset / rowHeight).roundToInt()
                                            val to = (i + steps).coerceIn(0, now.size - 1)
                                            if (i >= 0 && to != i) {
                                                live.value = now.toMutableList().apply { add(to, removeAt(i)) }
                                                offset -= (to - i) * rowHeight
                                            }
                                        },
                                    )
                                },
                            )
                            Text(
                                "${index + 1}",
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier
                                    .padding(horizontal = 8.dp)
                                    .width(20.dp),
                            )
                            Avatar(u.avatar, u.name.orEmpty(), u.key)
                        }
                    },
                    trailingContent = { IconButton(onClick = { onMenu(u) }) { Icon(Icons.Filled.MoreVert, stringResource(R.string.set_more)) } },
                    elevation = ListItemDefaults.elevation(if (isDragged) 4.dp else 0.dp),
                    modifier = Modifier
                        .onSizeChanged { if (it.height > 0) rowHeight = it.height }
                        .zIndex(if (isDragged) 1f else 0f)
                        .graphicsLayer { translationY = if (isDragged) offset else 0f }
                        .clickable { onOpen(u) },
                ) { Text(u.display, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            }
        }
    }
}
