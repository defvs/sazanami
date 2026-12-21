package io.github.defvs.sazanami.groups

import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.background
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.settings.Avatar
import io.github.defvs.sazanami.settings.ConfirmDialog
import io.github.defvs.sazanami.settings.ErrorLine
import io.github.defvs.sazanami.settings.Fmt
import io.github.defvs.sazanami.settings.IdentitiesAnswer
import io.github.defvs.sazanami.settings.IdentityRow
import io.github.defvs.sazanami.settings.MonoText
import io.github.defvs.sazanami.settings.NoteLine
import io.github.defvs.sazanami.settings.SectionHeader
import io.github.defvs.sazanami.settings.SznTopBar
import io.github.defvs.sazanami.settings.copyText
import io.github.defvs.sazanami.settings.rememberFolderPicker
import io.github.defvs.sazanami.settings.rememberOpen
import io.github.defvs.sazanami.settings.rememberPolled
import io.github.defvs.sazanami.settings.shareText
import io.github.defvs.sazanami.settings.shownPath
import kotlinx.coroutines.launch
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

/** `POST /api/groups` and `/api/groups/join` with the identity acted as (null: the main one). */
@Serializable
private data class CreateBody(val name: String, @SerialName("as") val asKey: String? = null)

@Serializable
private data class JoinAsBody(val link: String, @SerialName("as") val asKey: String? = null)

@Serializable
private data class FolderBody(val path: String)

/** What a group's state says, in a few words ("" for a group the node is in as a member). */
@Composable
fun stateText(state: String, role: String, error: String?): String = when (state) {
    "joining" -> stringResource(R.string.grp_waiting)
    "refused" -> when (error) {
        "used" -> stringResource(R.string.grp_refused_used)
        "expired" -> stringResource(R.string.grp_refused_expired)
        "unknown" -> stringResource(R.string.grp_refused_unknown)
        "cancelled" -> stringResource(R.string.grp_refused_cancelled)
        "removed" -> stringResource(R.string.grp_refused_removed)
        null, "" -> stringResource(R.string.grp_refused)
        else -> error
    }
    "removed" -> stringResource(R.string.grp_removed)
    else -> if (role == "founder") stringResource(R.string.grp_founder) else ""
}

/** The groups list: New group…, Join group…, and each group with its members or its state. */
@Composable
fun GroupsPane(nav: Navigator) {
    val api = LocalAppServices.current.api
    val groups = rememberPolled(everyMs = 5000) { api.get<GroupsAnswer>("/api/groups") }
    Scaffold(topBar = { SznTopBar(stringResource(R.string.grp_groups), nav) }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            Row(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilledTonalButton(onClick = { nav.navigate(Route.GroupNew) }) {
                    Icon(Icons.Filled.Add, null, Modifier.size(ButtonDefaults.IconSize))
                    Text(stringResource(R.string.grp_new), Modifier.padding(start = ButtonDefaults.IconSpacing))
                }
                OutlinedButton(onClick = { nav.navigate(Route.GroupJoin()) }) { Text(stringResource(R.string.grp_join)) }
            }
            ErrorLine(groups.failure?.message, Modifier.padding(16.dp))
            val list = groups.value?.groups.orEmpty()
            if (groups.value != null && list.isEmpty()) {
                NoteLine(stringResource(R.string.grp_none), Modifier.padding(16.dp))
            }
            if (list.isNotEmpty()) Box(Modifier.padding(top = 8.dp))
            list.sortedBy { it.name.lowercase() }.forEach { g ->
                val state = stateText(g.state, g.role, g.error)
                val line = listOfNotNull(
                    if (g.state == "joined") pluralMembers(g.members) else null,
                    state.ifEmpty { null },
                ).joinToString(" · ")
                ListItem(
                    supportingContent = { Text(line) },
                    leadingContent = { GroupIcon() },
                    modifier = Modifier.clickable { nav.navigate(Route.Group(g.id)) },
                ) { Text(g.name, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            }
        }
    }
}

@Composable
private fun pluralMembers(n: Int): String = pluralStringResource(R.plurals.grp_members_n, n, Fmt.count(n.toLong()))

@Composable
private fun GroupIcon() {
    Box(
        Modifier
            .size(40.dp)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.tertiaryContainer),
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Outlined.Groups, null, tint = MaterialTheme.colorScheme.onTertiaryContainer)
    }
}

/**
 * A group's page: its state, its members (the founder may remove one), its folder (Change…), and for the founder
 * its invites (Invite…, each open one's link, Cancel invite); Leave, Stop joining or Forget for the others.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GroupPage(nav: Navigator, id: String) {
    val api = LocalAppServices.current.api
    val scope = rememberCoroutineScope()
    val detail = rememberPolled(id, everyMs = 5000) { api.get<GroupDetail>("/api/groups/" + Uri.encode(id)) }
    val g = detail.value
    var error by remember { mutableStateOf<String?>(null) }
    var removing by rememberOpen<Member>()
    var leaving by remember { mutableStateOf(false) }
    var inviteSheet by rememberOpen<String>()
    var menu by remember { mutableStateOf(false) }
    val pickFolder = rememberFolderPicker { r ->
        r.onSuccess { path ->
            scope.launch {
                val res = api.post<JsonObject, FolderBody>("/api/groups/${Uri.encode(id)}/folder", FolderBody(path))
                error = (res as? ApiResult.Failure)?.message
                detail.reload()
            }
        }.onFailure { error = it.message }
    }

    val verb = when (g?.state) {
        "joining" -> stringResource(R.string.grp_stop_joining)
        "joined" -> stringResource(R.string.grp_leave)
        else -> stringResource(R.string.grp_forget)
    }
    // The question's verb, as the desktop words it: "Leave <group>?", "Forget <group>?".
    val askVerb = when (g?.state) {
        "joining" -> stringResource(R.string.grp_stop_joining)
        "joined" -> stringResource(R.string.grp_leave_verb)
        else -> stringResource(R.string.grp_forget_verb)
    }
    Scaffold(topBar = {
        SznTopBar(g?.name ?: "", nav, subtitle = g?.let { stateText(it.state, it.role, it.error) }) {
            if (g != null && !g.isFounder && g.state == "joined") {
                Box {
                    IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreVert, stringResource(R.string.set_more)) }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(text = { Text(verb) }, onClick = {
                            menu = false
                            leaving = true
                        })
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
            ErrorLine(detail.failure?.message, Modifier.padding(horizontal = 16.dp))
            ErrorLine(error, Modifier.padding(horizontal = 16.dp))
            if (g == null) return@Column
            if (g.state == "joining" && g.expiresMs != null) {
                NoteLine(stringResource(R.string.grp_invite_valid_until, Fmt.day(g.expiresMs)), Modifier.padding(horizontal = 16.dp))
            }
            if (g.isFounder) {
                FilledTonalButton(
                    onClick = { nav.navigate(Route.GroupInvite(id)) },
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                ) {
                    Icon(Icons.Filled.Add, null, Modifier.size(ButtonDefaults.IconSize))
                    Text(stringResource(R.string.grp_invite), Modifier.padding(start = ButtonDefaults.IconSpacing))
                }
            } else if (g.state != "joined") {
                OutlinedButton(onClick = { leaving = true }, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                    Text(verb)
                }
            }

            if (g.state == "joined") {
                SectionHeader(stringResource(R.string.grp_members))
                g.members.filter { it.state != "removed" }.forEach { m ->
                    val tags = listOfNotNull(
                        stringResource(R.string.grp_founder).takeIf { m.isFounder },
                        stringResource(R.string.set_you).takeIf { m.you },
                        stringResource(R.string.grp_online).takeIf { m.online && !m.you },
                    )
                    ListItem(
                        supportingContent = {
                            Column {
                                // Unnamed members already show the fingerprint as their title.
                                if (!m.name.isNullOrBlank()) MonoText(Fmt.groups(m.fp), maxLines = 1)
                                if (tags.isNotEmpty()) Text(tags.joinToString(" · "))
                            }
                        },
                        leadingContent = {
                            Box {
                                Avatar(null, m.name.orEmpty(), m.key)
                                if (m.online && !m.you) {
                                    Box(
                                        Modifier
                                            .size(12.dp)
                                            .align(Alignment.BottomEnd)
                                            .clip(CircleShape)
                                            .background(MaterialTheme.colorScheme.surface)
                                            .padding(2.dp)
                                            .clip(CircleShape)
                                            .background(MaterialTheme.colorScheme.primary),
                                    )
                                }
                            }
                        },
                        trailingContent = if (g.isFounder && !m.you && !m.isFounder) {
                            { TextButton(onClick = { removing = m }) { Text(stringResource(R.string.grp_remove)) } }
                        } else {
                            null
                        },
                        modifier = Modifier.clickable(enabled = !m.you) { nav.navigate(Route.User(m.key)) },
                    ) { Text(m.display, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                }
                if (g.folder != null) {
                    SectionHeader(stringResource(R.string.grp_folder))
                    ListItem(
                        supportingContent = { Text(stringResource(R.string.grp_folder_line)) },
                        trailingContent = { TextButton(onClick = { pickFolder(g.folder) }) { Text(stringResource(R.string.grp_change)) } },
                    ) { Text(shownPath(g.folder), maxLines = 2, overflow = TextOverflow.MiddleEllipsis) }
                }
            }

            if (g.isFounder && g.invites.isNotEmpty()) {
                SectionHeader(stringResource(R.string.grp_invites))
                g.invites.sortedByDescending { it.createdMs ?: 0 }.forEach { x ->
                    ListItem(
                        supportingContent = {
                            Text(listOf(stringResource(R.string.grp_made_x, Fmt.stamp(x.createdMs)), inviteState(x)).joinToString(" · "))
                        },
                        modifier = Modifier.clickable(enabled = x.state == "open") { inviteSheet = x.id },
                    ) { Text(x.name?.ifBlank { null } ?: stringResource(R.string.grp_one_person)) }
                }
            }
        }
    }

    inviteSheet?.let { inv ->
        val x = g?.invites?.firstOrNull { it.id == inv && it.state == "open" }
        if (x != null) {
            ModalBottomSheet(onDismissRequest = { inviteSheet = null }) {
                Column(Modifier.padding(start = 24.dp, end = 24.dp, bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    InviteLinkBox(api, id, x, g.name) {
                        inviteSheet = null
                        detail.reload()
                    }
                }
            }
        }
    }
    removing?.let { m ->
        ConfirmDialog(
            title = stringResource(R.string.grp_remove_q, m.display, g?.name ?: ""),
            confirm = stringResource(R.string.grp_remove),
            onDismiss = { removing = null },
            onConfirm = {
                scope.launch {
                    val r = api.post<JsonObject, MemberBody>("/api/groups/${Uri.encode(id)}/remove", MemberBody(m.key))
                    error = (r as? ApiResult.Failure)?.message
                    detail.reload()
                }
            },
        )
    }
    if (leaving && g != null) {
        ConfirmDialog(
            title = stringResource(R.string.grp_verb_q, askVerb, g.name),
            confirm = askVerb,
            onDismiss = { leaving = false },
            onConfirm = {
                scope.launch {
                    when (val r = api.post<JsonObject, JsonObject>("/api/groups/${Uri.encode(id)}/leave", JsonObject(emptyMap()))) {
                        is ApiResult.Ok -> nav.back()
                        is ApiResult.Failure -> error = r.message
                    }
                }
            },
        )
    }
}

@Composable
private fun inviteState(x: Invite): String = when (x.state) {
    "open" -> stringResource(R.string.grp_open_until, Fmt.day(x.expiresMs))
    "used" -> stringResource(R.string.grp_used_by, x.usedBy?.display ?: "")
    "expired" -> stringResource(R.string.grp_expired)
    "cancelled" -> stringResource(R.string.grp_cancelled)
    else -> ""
}

/** An open invite's link: Copy, Share…, Cancel invite, and whom it is for. */
@Composable
private fun InviteLinkBox(api: SznApi, groupId: String, x: Invite, groupName: String, onCancelled: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    val link = x.link.orEmpty()
    val shareTitle = stringResource(R.string.grp_invite_to, groupName)
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier.fillMaxWidth(),
    ) {
        MonoText(link, Modifier.padding(12.dp), maxLines = 4)
    }
    NoteLine(
        stringResource(
            R.string.grp_invite_note,
            x.name?.ifBlank { null } ?: stringResource(R.string.grp_one_person),
            Fmt.day(x.expiresMs),
        ),
    )
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        OutlinedButton(onClick = { copyText(context, "Sazanami", link) }, enabled = link.isNotEmpty()) {
            Icon(Icons.Filled.ContentCopy, null, Modifier.size(ButtonDefaults.IconSize))
            Text(stringResource(R.string.set_copy), Modifier.padding(start = ButtonDefaults.IconSpacing))
        }
        OutlinedButton(
            onClick = { shareText(context, link, shareTitle) },
            enabled = link.isNotEmpty(),
        ) {
            Icon(Icons.Filled.Share, null, Modifier.size(ButtonDefaults.IconSize))
            Text(stringResource(R.string.set_share_dots), Modifier.padding(start = ButtonDefaults.IconSpacing))
        }
    }
    TextButton(onClick = {
        scope.launch {
            val r = api.post<JsonObject, JsonObject>("/api/groups/${Uri.encode(groupId)}/invites/${Uri.encode(x.id)}/cancel", JsonObject(emptyMap()))
            when (r) {
                is ApiResult.Ok -> onCancelled()
                is ApiResult.Failure -> error = r.message
            }
        }
    }) { Text(stringResource(R.string.grp_cancel_invite), color = MaterialTheme.colorScheme.error) }
    ErrorLine(error)
}

/** The node's active identities, for the "As" choice (shown only with more than one). */
@Composable
private fun rememberActive(api: SznApi): List<IdentityRow> {
    val ids = rememberPolled(everyMs = 0) { api.get<IdentitiesAnswer>("/api/identities") }
    return ids.value?.identities.orEmpty().filter { it.state == "active" }
}

/** "As <name>" with a menu of identities, for a node with more than one. */
@Composable
private fun AsChoice(active: List<IdentityRow>, asKey: String?, onPick: (String?) -> Unit) {
    if (active.size < 2) return
    var open by remember { mutableStateOf(false) }
    val current = active.firstOrNull { it.key == asKey } ?: active.firstOrNull { it.main }
    Box {
        TextButton(onClick = { open = true }) { Text(stringResource(R.string.set_as_x, current?.display ?: "")) }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            active.forEach { i ->
                DropdownMenuItem(text = { Text(i.display) }, onClick = {
                    open = false
                    onPick(if (i.main) null else i.key)
                })
            }
        }
    }
}

/** A dialog's frame: a title, its content, the buttons. */
@Composable
private fun DialogFrame(title: String, buttons: @Composable () -> Unit, content: @Composable () -> Unit) {
    Surface(shape = MaterialTheme.shapes.extraLarge, color = MaterialTheme.colorScheme.surfaceContainerHigh, tonalElevation = 6.dp) {
        Column(Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(title, style = MaterialTheme.typography.headlineSmall)
            content()
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                buttons()
            }
        }
    }
}

/** A one-field prompt (New group, Join a group, Invite someone): its field, a refusal, Cancel and its action. */
@Composable
private fun PromptDialog(
    title: String,
    label: String,
    action: String,
    initial: String = "",
    mono: Boolean = false,
    extra: @Composable () -> Unit = {},
    onCancel: () -> Unit,
    onAction: suspend (String) -> String?,
) {
    val scope = rememberCoroutineScope()
    var text by rememberSaveable { mutableStateOf(initial) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) {
        try {
            focus.requestFocus()
        } catch (_: IllegalStateException) {
            // The field is not on screen yet.
        }
    }
    val go: () -> Unit = {
        if (text.isNotBlank() && !busy) {
            busy = true
            error = null
            scope.launch {
                error = onAction(text.trim())
                busy = false
            }
        }
    }
    DialogFrame(title, buttons = {
        if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        TextButton(onClick = onCancel) { Text(stringResource(R.string.set_cancel)) }
        Button(onClick = go, enabled = text.isNotBlank() && !busy) { Text(action) }
    }) {
        OutlinedTextField(
            value = text,
            onValueChange = {
                text = it
                error = null
            },
            label = { Text(label) },
            singleLine = !mono,
            maxLines = 4,
            isError = error != null,
            textStyle = if (mono) MaterialTheme.typography.bodyMedium.copy(fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace) else MaterialTheme.typography.bodyLarge,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go, autoCorrectEnabled = !mono),
            keyboardActions = KeyboardActions(onGo = { go() }),
            modifier = Modifier
                .fillMaxWidth()
                .focusRequester(focus),
        )
        extra()
        ErrorLine(error)
    }
}

/** New group: a name (and the identity it is made as); then its page, and the prompt for its first invite. */
@Composable
fun GroupNewDialog(nav: Navigator) {
    val api = LocalAppServices.current.api
    val active = rememberActive(api)
    var asKey by rememberSaveable { mutableStateOf<String?>(null) }
    PromptDialog(
        title = stringResource(R.string.grp_new_title),
        label = stringResource(R.string.set_name),
        action = stringResource(R.string.grp_create),
        extra = { AsChoice(active, asKey) { asKey = it } },
        onCancel = { nav.back() },
    ) { name ->
        when (val r = api.post<GroupSummary, CreateBody>("/api/groups", CreateBody(name, asKey))) {
            is ApiResult.Ok -> {
                nav.replace(Route.Group(r.value.id))
                nav.navigate(Route.GroupInvite(r.value.id))
                null
            }
            is ApiResult.Failure -> r.message
        }
    }
}

/** Join a group: its invite link (pasted, or from a link opened with the app); then its page. */
@Composable
fun GroupJoinDialog(nav: Navigator, link: String) {
    val api = LocalAppServices.current.api
    val active = rememberActive(api)
    var asKey by rememberSaveable { mutableStateOf<String?>(null) }
    PromptDialog(
        title = stringResource(R.string.grp_join_title),
        label = stringResource(R.string.grp_join_hint),
        action = stringResource(R.string.grp_join_action),
        initial = link,
        mono = true,
        extra = { AsChoice(active, asKey) { asKey = it } },
        onCancel = { nav.back() },
    ) { l ->
        when (val r = api.post<GroupSummary, JoinAsBody>("/api/groups/join", JoinAsBody(l, asKey))) {
            is ApiResult.Ok -> {
                nav.replace(Route.Group(r.value.id))
                null
            }
            is ApiResult.Failure -> r.message
        }
    }
}

/** An invite as saved state (its JSON). */
private val InviteSaver = Saver<Invite?, String>(
    save = { it?.let { i -> ApiJson.encodeToString(Invite.serializer(), i) } },
    restore = { ApiJson.decodeFromString(Invite.serializer(), it) },
)

/** Invite someone: whom it is for (the name members see until they have their own), then the link to hand over. */
@Composable
fun GroupInviteDialog(nav: Navigator, id: String) {
    InviteSteps(LocalAppServices.current.api, id, onClose = { nav.back() })
}

/** [GroupInviteDialog]'s steps for the group [id]; [onClose] leaves them. */
@Composable
internal fun InviteSteps(api: SznApi, id: String, onClose: () -> Unit) {
    val group = rememberPolled(id, everyMs = 0) { api.get<GroupDetail>("/api/groups/" + Uri.encode(id)) }
    // Saved: the activity made again (a turn of the phone) still shows the link, and no second invite is made.
    var made by rememberSaveable(stateSaver = InviteSaver) { mutableStateOf<Invite?>(null) }
    val name = group.value?.name ?: ""
    val m = made
    if (m == null) {
        PromptDialog(
            title = stringResource(R.string.grp_invite_title, name),
            label = stringResource(R.string.grp_their_name),
            action = stringResource(R.string.grp_make_link),
            onCancel = { onClose() },
        ) { who ->
            when (val r = api.post<Invite, InviteBody>("/api/groups/${Uri.encode(id)}/invite", InviteBody(who))) {
                is ApiResult.Ok -> {
                    made = r.value
                    null
                }
                is ApiResult.Failure -> r.message
            }
        }
    } else {
        DialogFrame(stringResource(R.string.grp_invite_title, name), buttons = {
            Button(onClick = { onClose() }) { Text(stringResource(R.string.grp_done)) }
        }) {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                InviteLinkBox(api, id, m, name) { onClose() }
            }
        }
    }
}
