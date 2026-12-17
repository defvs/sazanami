package io.github.defvs.sazanami.library

import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Block
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.VerifiedUser
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.LocalCanPop
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.serializer

/** A user's page: who they are to this node, and the releases they signed, a page at a time. */
class UserModel(private val api: SznApi, val key: String) : ViewModel() {
    var info by mutableStateOf<KeyInfo?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    val releases = Pager(api, serializer<BrowsePage<ReleaseRow>>(), 60) {}

    init {
        viewModelScope.launch { releases.reset("/api/browse?kind=releases&by=${enc(key)}&sort=date&desc=true") }
    }

    suspend fun load() {
        when (val r = api.get<KeyInfo>("/api/key/" + enc(key))) {
            is ApiResult.Ok -> {
                if (r.value != info) info = r.value
                error = null
            }
            is ApiResult.Failure -> if (info == null) error = r.message
        }
    }

    suspend fun reload() {
        load()
        releases.refresh()
    }

    /** Follow, trust, block or their undoing; null when done, else why not. */
    suspend fun act(path: String): String? {
        busy = true
        val r = api.post<JsonObject, JsonObject>(path, buildJsonObject { put("key", key) })
        busy = false
        return when (r) {
            is ApiResult.Ok -> {
                load()
                LibState.touch()
                null
            }
            is ApiResult.Failure -> r.message
        }
    }
}

/**
 * A user, by key: their picture, name, fingerprint, how this node knows them, their groups, records, feed and about;
 * Edit profile (you), Follow or Unfollow, Trust, Block, Copy follow link; then the releases they signed, the users they
 * trust and those who trust them.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UserScreen(nav: Navigator, key: String) {
    val services = LocalAppServices.current
    val model = viewModel(key = "user:$key") { UserModel(services.api, key) }
    val snackbar = remember { SnackbarHostState() }
    val actions = rememberLibActions(nav, snackbar)
    val scope = rememberCoroutineScope()
    val grid = rememberLazyGridState()
    val scrolled by remember { derivedStateOf { grid.firstVisibleItemIndex > 0 } }
    var ask by remember { mutableStateOf<Ask?>(null) }
    var menu by remember { mutableStateOf<LibMenu?>(null) }

    LaunchedEffect(Unit) { model.load() }
    WatchLibrary { model.reload() }
    LoadOnScroll(grid, 12, Unit) { model.releases.more() }

    val u = model.info
    val name = LibFmt.userName(u?.asRow())
    fun act(path: String, done: String? = null) {
        scope.launch {
            val failed = model.act(path)
            if (failed != null) actions.say(failed) else if (done != null) actions.say(done)
        }
    }
    val share: (String) -> Unit = { link ->
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
        actions.context.startActivity(Intent.createChooser(send, null))
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    if (LocalCanPop.current) {
                        IconButton(onClick = { nav.back() }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    }
                },
                title = {
                    if (scrolled && u != null) {
                        Text(
                            name,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            fontFamily = if (u.name.isNullOrBlank()) FontFamily.Monospace else null,
                        )
                    }
                },
                actions = {
                    val link = u?.link
                    if (u != null && u.local && !link.isNullOrEmpty()) {
                        IconButton(onClick = { share(link) }) {
                            Icon(Icons.Filled.Share, contentDescription = stringResource(R.string.lib_share_follow_link))
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        when {
            u == null && model.error != null -> ListMessage(model.error.orEmpty(), Modifier.padding(padding), error = true)
            u == null -> Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            else -> BoxWithConstraints(Modifier.padding(padding).fillMaxSize()) {
                val wide = maxWidth >= 600.dp
                val cols = perRow(maxWidth)
                val unfollowQ = stringResource(R.string.lib_unfollow_q, name)
                val unfollow = stringResource(R.string.lib_unfollow)
                val blockQ = stringResource(R.string.lib_block_q, name)
                val block = stringResource(R.string.lib_block)
                val following = stringResource(R.string.lib_following, name)
                val linkLabel = stringResource(R.string.lib_follow_link)
                LazyVerticalGrid(
                    columns = GridCells.Fixed(cols),
                    state = grid,
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    fullItem(key = "head") {
                        UserHead(u, wide, actions)
                    }
                    fullItem(key = "buttons") {
                        UserButtons(
                            u, model.busy,
                            onEdit = { nav.navigate(Route.SettingsProfile) },
                            onFollow = { act("/api/follow", following) },
                            onUnfollow = { ask = Ask(unfollowQ, unfollow) { act("/api/unfollow") } },
                            onTrust = { act(if (u.youTrust) "/api/untrust" else "/api/trust") },
                            onBlock = {
                                if (u.youBlock) act("/api/unblock") else ask = Ask(blockQ, block) { act("/api/block") }
                            },
                            onCopy = { u.link?.let { actions.copy(linkLabel, it) } },
                        )
                    }
                    val rel = model.releases
                    if (rel.items.isNotEmpty()) {
                        fullItem(key = "rel-head") { SectionHeader(stringResource(R.string.lib_releases), rel.total, null) }
                        items(rel.items, key = { "rel:" + it.id }) { r ->
                            ReleaseTile(r, { actions.openRelease(r.id) }, { menu = LibMenu.ForRelease(r) })
                        }
                        pagerTail(rel)
                    }
                    val trusts = u.trusts.filter { it.cls != "blocked" }
                    if (trusts.isNotEmpty()) {
                        fullItem(key = "trusts") {
                            Column {
                                SectionHeader(stringResource(R.string.lib_trusts), trusts.size, null)
                                UserRowList(trusts, actions)
                            }
                        }
                    }
                    if (u.trustedBy.isNotEmpty()) {
                        fullItem(key = "trusted-by") {
                            Column {
                                SectionHeader(stringResource(R.string.lib_trusted_by_title), u.trustedBy.size, null)
                                UserRowList(u.trustedBy, actions)
                            }
                        }
                    }
                }
            }
        }
    }

    ask?.let { a ->
        AlertDialog(
            onDismissRequest = { ask = null },
            title = { Text(a.title) },
            confirmButton = {
                TextButton(onClick = {
                    ask = null
                    a.run()
                }) { Text(a.confirm) }
            },
            dismissButton = { TextButton(onClick = { ask = null }) { Text(stringResource(R.string.lib_cancel)) } },
        )
    }
    menu?.let { LibMenuSheet(it, actions) { menu = null } }
}

/** The class a user page shows: `own` for your identities, else the key's class. */
private fun pageClass(u: KeyInfo): String = if (u.local) "own" else u.cls.ifEmpty { "other" }

@Composable
private fun UserHead(u: KeyInfo, wide: Boolean, actions: LibActions) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val row = u.asRow()
    Column {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            UserAvatar(row, if (wide) 168.dp else 96.dp)
            Column(Modifier.weight(1f)) {
                val unnamed = u.name.isNullOrBlank()
                Text(
                    LibFmt.userName(row),
                    style = if (wide) MaterialTheme.typography.headlineMedium else MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                    fontFamily = if (unnamed) FontFamily.Monospace else null,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!unnamed && !u.fp.isNullOrEmpty()) {
                    Text(LibFmt.fpGroups(u.fp), style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace, color = muted)
                }
                Spacer(Modifier.height(4.dp))
                Text(classLine(u, actions), style = MaterialTheme.typography.bodyMedium, color = muted)
                val groups = u.groups.mapNotNull { it.name?.takeIf { n -> n.isNotBlank() } }
                if (groups.isNotEmpty()) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Icon(Icons.Filled.Groups, contentDescription = null, tint = muted, modifier = Modifier.size(16.dp))
                        Text(stringResource(R.string.lib_member_of, groups.joinToString(", ")), style = MaterialTheme.typography.bodyMedium, color = muted)
                    }
                }
                Text(
                    pluralStringResource(R.plurals.lib_records, u.records, LibFmt.count(u.records.toLong())),
                    style = MaterialTheme.typography.bodyMedium,
                    color = muted,
                )
                val q = u.quota
                if (q != null && pageClass(u) != "own") {
                    val color = when (q.level) {
                        "over" -> MaterialTheme.colorScheme.error
                        "near" -> MaterialTheme.colorScheme.tertiary
                        else -> muted
                    }
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (q.level != "ok") Icon(Icons.Filled.Warning, contentDescription = null, tint = color, modifier = Modifier.size(16.dp))
                        Text(
                            stringResource(R.string.lib_feed, quotaWord(q)) + when (q.level) {
                                "over" -> " · " + stringResource(R.string.lib_over_limit)
                                "near" -> " · " + stringResource(R.string.lib_near_limit)
                                else -> ""
                            },
                            style = MaterialTheme.typography.bodyMedium,
                            color = color,
                        )
                    }
                }
                if (wide) About(u)
            }
        }
        if (!wide) About(u, Modifier.padding(horizontal = 8.dp))
    }
}

@Composable
private fun About(u: KeyInfo, modifier: Modifier = Modifier) {
    val about = u.about?.takeIf { it.isNotBlank() } ?: return
    Text(about, style = MaterialTheme.typography.bodyLarge, modifier = modifier.padding(top = 8.dp))
}

/** "Your main identity", "Followed · priority 1", "Blocked", "Trusted by <links>", "Not followed". */
@Composable
private fun classLine(u: KeyInfo, actions: LibActions): AnnotatedString {
    val link = linkStyles()
    return when (pageClass(u)) {
        "own" -> AnnotatedString(
            stringResource(if (u.key == LibState.mainKey) R.string.lib_user_main_identity else R.string.lib_user_identity),
        )
        "followed" -> AnnotatedString(stringResource(R.string.lib_followed_priority, u.priority ?: 0))
        "blocked" -> AnnotatedString(stringResource(R.string.lib_user_blocked))
        "trusted" -> if (u.trustedBy.isEmpty()) {
            AnnotatedString(stringResource(R.string.lib_user_not_followed))
        } else {
            val by = stringResource(R.string.lib_trusted_by_line)
            buildAnnotatedString {
                append(by)
                append(" ")
                u.trustedBy.forEachIndexed { i, t ->
                    if (i > 0) append(", ")
                    appendLink(LibFmt.userName(t), "user:" + t.key, link) { actions.openUser(t.key) }
                }
            }
        }
        else -> AnnotatedString(stringResource(R.string.lib_user_not_followed))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UserButtons(
    u: KeyInfo,
    busy: Boolean,
    onEdit: () -> Unit,
    onFollow: () -> Unit,
    onUnfollow: () -> Unit,
    onTrust: () -> Unit,
    onBlock: () -> Unit,
    onCopy: () -> Unit,
) {
    val cls = pageClass(u)
    FlowRow(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (cls == "own") {
            Second(stringResource(R.string.lib_edit_profile), Icons.Filled.Edit, true, onEdit)
        } else {
            if (u.followed) {
                OutlinedButton(onClick = onUnfollow, enabled = !busy) { Text(stringResource(R.string.lib_unfollow)) }
            } else if (cls != "blocked") {
                Button(onClick = onFollow, enabled = !busy) {
                    Icon(Icons.Filled.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.lib_follow))
                }
            }
            if (cls != "blocked" && !u.youBlock) {
                Second(
                    stringResource(if (u.youTrust) R.string.lib_stop_trusting else R.string.lib_trust),
                    Icons.Filled.VerifiedUser,
                    !busy,
                    onTrust,
                )
            }
            Second(stringResource(if (u.youBlock) R.string.lib_unblock else R.string.lib_block), Icons.Filled.Block, !busy, onBlock)
        }
        if (!u.link.isNullOrEmpty()) Second(stringResource(R.string.lib_copy_follow_link), Icons.Filled.ContentCopy, true, onCopy)
    }
}

@Composable
private fun Second(label: String, icon: ImageVector, enabled: Boolean, onClick: () -> Unit) {
    OutlinedButton(onClick = onClick, enabled = enabled) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(label)
    }
}
