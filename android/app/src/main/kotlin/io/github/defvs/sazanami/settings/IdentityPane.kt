package io.github.defvs.sazanami.settings

import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.ffi.Identity
import io.github.defvs.sazanami.ffi.NewIdentity
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.setup.Fact
import io.github.defvs.sazanami.setup.HaveIdentityForm
import io.github.defvs.sazanami.setup.IdentityActions
import io.github.defvs.sazanami.setup.IdentityChoice
import io.github.defvs.sazanami.setup.NewIdentityForm
import io.github.defvs.sazanami.setup.PassphraseField
import io.github.defvs.sazanami.setup.PickedField
import io.github.defvs.sazanami.setup.RecoveryWordsPage
import io.github.defvs.sazanami.setup.StepButtons
import io.github.defvs.sazanami.setup.StepHeading
import io.github.defvs.sazanami.setup.StepPage
import io.github.defvs.sazanami.setup.displayName
import io.github.defvs.sazanami.setup.keyFileLocked
import io.github.defvs.sazanami.setup.openDocument
import io.github.defvs.sazanami.setup.rememberOpenKeyFile
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

/** The profile (name, about, picture) of one of the node's identities. [key]: the identity (`szn1…`). */
@Serializable
data class ProfileOf(val key: String) : Route

/** Add an identity: its steps full screen (the choice, the form, the words, its name). */
@Serializable
data object AddIdentitySteps : Route {
    override val fullScreen get() = true
}

/** A device's name as the identity pane shows it. */
@Composable
private fun deviceName(d: DeviceRow): String = when {
    d.isThis -> stringResource(R.string.set_this_device)
    !d.label.isNullOrBlank() -> d.label
    else -> stringResource(R.string.set_unnamed)
}

/**
 * Settings, Identity: the node's identities (one picked: the main one by default), the picked one's follow link
 * (Copy, Share…), its profile and its devices (Revoke, with the identity's root key file).
 */
@Composable
fun IdentityPane(nav: Navigator) {
    val services = LocalAppServices.current
    val api = services.api
    val context = LocalContext.current
    val ids = rememberPolled(everyMs = 0) { api.get<IdentitiesAnswer>("/api/identities") }
    val known = remember { mutableStateMapOf<String, KeyInfo>() }
    val list = ids.value?.identities.orEmpty()
    LaunchedEffect(list) {
        list.forEach { i -> api.get<KeyInfo>("/api/key/" + Uri.encode(i.key)).getOrNull()?.let { known[i.key] = it } }
    }
    var picked by rememberSaveable { mutableStateOf<String?>(null) }
    val uid = picked?.takeIf { k -> list.any { it.key == k } } ?: list.firstOrNull { it.main }?.key ?: list.firstOrNull()?.key
    val me = list.firstOrNull { it.key == uid }
    val asKey = uid.takeIf { me?.main == false }
    val link = rememberPolled(uid, everyMs = 0) {
        if (uid == null) ApiResult.Ok(LinkAnswer()) else api.get<LinkAnswer>("/api/link" + asQuery(asKey))
    }
    val devices = rememberPolled(uid, everyMs = 0) {
        if (uid == null) ApiResult.Ok(DevicesAnswer()) else api.get<DevicesAnswer>("/api/devices" + asQuery(asKey))
    }
    var revoking by rememberOpen<DeviceRow>()

    Scaffold(topBar = { SznTopBar(stringResource(R.string.set_identity), nav) }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState()),
        ) {
            FilledTonalButton(
                onClick = { nav.navigate(AddIdentitySteps) },
                modifier = Modifier.padding(horizontal = 16.dp),
            ) {
                Icon(Icons.Filled.Add, null, Modifier.size(ButtonDefaults.IconSize))
                Text(stringResource(R.string.set_add_identity), Modifier.padding(start = ButtonDefaults.IconSpacing))
            }
            ErrorLine(ids.failure?.message, Modifier.padding(16.dp))
            SectionHeader(stringResource(R.string.set_identities))
            list.forEach { i ->
                val info = known[i.key]
                val role = when (i.state) {
                    "waiting" -> stringResource(R.string.set_waiting_to_join)
                    "revoked" -> stringResource(R.string.set_revoked)
                    else -> if (i.main) stringResource(R.string.set_main) else null
                }
                val selected = i.key == uid && list.size > 1
                ListItem(
                    supportingContent = {
                        Column {
                            // Unnamed rows already show the fingerprint as their title.
                            if (!i.name.isNullOrBlank()) MonoText(Fmt.groups(i.fp), maxLines = 1)
                            Text(
                                listOfNotNull(role, info?.let { stringResource(R.string.set_records_n, Fmt.count(it.records)) })
                                    .joinToString(" · "),
                            )
                        }
                    },
                    leadingContent = { Avatar(info?.avatar, i.name.orEmpty(), i.key, selected = selected) },
                    colors = if (selected) {
                        ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.secondaryContainer)
                    } else {
                        ListItemDefaults.colors()
                    },
                    modifier = Modifier.clickable { picked = i.key },
                ) { Text(i.display, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            }

            if (me == null) return@Column
            SectionHeader(stringResource(R.string.set_follow_link))
            Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val l = link.value?.link.orEmpty()
                val shareTitle = stringResource(R.string.set_follow_link)
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                    shape = MaterialTheme.shapes.medium,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    MonoText(l, Modifier.padding(12.dp))
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = { copyText(context, "Sazanami", l) }, enabled = l.isNotEmpty()) {
                        Icon(Icons.Filled.ContentCopy, null, Modifier.size(ButtonDefaults.IconSize))
                        Text(stringResource(R.string.set_copy), Modifier.padding(start = ButtonDefaults.IconSpacing))
                    }
                    OutlinedButton(
                        onClick = { shareText(context, l, shareTitle) },
                        enabled = l.isNotEmpty(),
                    ) {
                        Icon(Icons.Filled.Share, null, Modifier.size(ButtonDefaults.IconSize))
                        Text(stringResource(R.string.set_share_dots), Modifier.padding(start = ButtonDefaults.IconSpacing))
                    }
                }
            }

            SectionHeader(stringResource(R.string.set_profile))
            ListItem(
                supportingContent = { Text(stringResource(R.string.set_profile_line)) },
                leadingContent = { Avatar(known[me.key]?.avatar, me.name.orEmpty(), me.key) },
                trailingContent = { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null) },
                modifier = Modifier.clickable { nav.navigate(ProfileOf(me.key)) },
            ) { Text(me.display) }

            SectionHeader(stringResource(R.string.set_devices))
            ErrorLine(devices.failure?.message, Modifier.padding(horizontal = 16.dp))
            devices.value?.devices.orEmpty().forEach { d ->
                ListItem(
                    supportingContent = {
                        Column {
                            MonoText(Fmt.groups(d.fp), maxLines = 1)
                            val facts = listOfNotNull(
                                d.added?.let { stringResource(R.string.set_added_x, Fmt.day(it)) },
                                stringResource(R.string.set_revoked).takeIf { d.revoked },
                            )
                            if (facts.isNotEmpty()) Text(facts.joinToString(" · "))
                        }
                    },
                    trailingContent = if (!d.isThis && !d.revoked) {
                        { TextButton(onClick = { revoking = d }) { Text(stringResource(R.string.set_revoke)) } }
                    } else {
                        null
                    },
                ) { Text(deviceName(d)) }
            }
        }
    }

    val r = revoking
    if (r != null && me != null) {
        val label = r.label?.takeIf { it.isNotBlank() } ?: stringResource(R.string.set_device_x, Fmt.groups(r.fp.take(8)))
        RevokeDialog(
            node = services.node,
            identity = me.key,
            device = r,
            label = label,
            onDismiss = { revoking = null },
            onDone = {
                revoking = null
                devices.reload()
            },
        )
    }
}

/**
 * Revoke a device: the identity's root key file (picked), its passphrase when it has one, then the node signs the
 * revocation with it (keeping the device's records). The passphrase leaves memory with the dialog.
 */
@Composable
private fun RevokeDialog(
    node: NodeController,
    identity: String,
    device: DeviceRow,
    label: String,
    onDismiss: () -> Unit,
    onDone: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var file by remember { mutableStateOf<Uri?>(null) }
    var fileName by remember { mutableStateOf("") }
    var locked by remember { mutableStateOf(false) }
    var pass by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val pick = rememberOpenKeyFile { uri ->
        file = uri
        fileName = displayName(context, uri)
        error = null
        pass = ""
        scope.launch {
            keyFileLocked(context, uri).onSuccess { locked = it }.onFailure {
                locked = false
                error = it.message
            }
        }
    }
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text(stringResource(R.string.set_revoke_q, label), maxLines = 2, overflow = TextOverflow.Ellipsis) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                PickedField(
                    label = stringResource(R.string.setup_root_key_file),
                    value = fileName,
                    button = stringResource(R.string.set_choose),
                    onPick = pick,
                    placeholder = stringResource(R.string.setup_not_chosen),
                )
                if (locked) PassphraseField(pass, { pass = it; error = null }, stringResource(R.string.setup_passphrase))
                ErrorLine(error)
            }
        },
        confirmButton = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (busy) CircularProgressIndicator(Modifier.size(20.dp).padding(end = 8.dp), strokeWidth = 2.dp)
                Button(
                    onClick = {
                        val f = file ?: return@Button
                        busy = true
                        error = null
                        scope.launch {
                            val res = runCatching { openDocument(context, f, "r") }
                                .fold({ node.revokeDevice(identity, device.key, it, pass.takeIf { locked }) }, { Result.failure(it) })
                            busy = false
                            res.onSuccess {
                                pass = ""
                                onDone()
                            }.onFailure { error = it.message }
                        }
                    },
                    enabled = file != null && !busy && (!locked || pass.isNotEmpty()),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
                ) { Text(stringResource(R.string.set_revoke)) }
            }
        },
        dismissButton = {
            TextButton(onClick = {
                pass = ""
                onDismiss()
            }, enabled = !busy) { Text(stringResource(R.string.set_cancel)) }
        },
    )
}

/** An identity's profile: picture, name, about; Save and Revert. */
@Composable
fun ProfilePage(nav: Navigator, key: String?) {
    val services = LocalAppServices.current
    val api = services.api
    val scope = rememberCoroutineScope()
    val ids = rememberPolled(everyMs = 0) { api.get<IdentitiesAnswer>("/api/identities") }
    val me = ids.value?.identities?.let { l -> l.firstOrNull { it.key == key } ?: l.firstOrNull { it.main } }
    val profile = rememberProfileEditor(api, me)
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    Scaffold(topBar = { SznTopBar(stringResource(R.string.set_profile), nav, subtitle = me?.let { Fmt.groups(it.fp) }) }) { padding ->
        Column(
            Modifier
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (me == null) {
                ErrorLine(ids.failure?.message)
                return@Column
            }
            profile.Fields(withAbout = true)
            ErrorLine(error)
            ButtonRow {
                TextButton(onClick = { profile.revert() }, enabled = profile.changed && !busy) {
                    Text(stringResource(R.string.set_revert))
                }
                Button(
                    onClick = {
                        busy = true
                        error = null
                        scope.launch {
                            error = profile.save()
                            busy = false
                        }
                    },
                    enabled = profile.loaded && profile.changed && profile.name.isNotBlank() && !busy,
                ) { Text(stringResource(R.string.set_save)) }
            }
        }
    }
}

/** A profile being edited, kept through a configuration change (the activity made again): read once. */
internal class ProfileModel(api: SznApi, asKey: String?) : ViewModel() {
    val editor = ProfileEditor(api, asKey)
    private var reading: Job? = null

    fun start() {
        if (reading == null) reading = viewModelScope.launch { editor.load() }
    }
}

/** The profile editor of [me] (null while the identities load), read once. */
@Composable
internal fun rememberProfileEditor(api: SznApi, me: IdentityRow?): ProfileEditor {
    val asKey = me?.key?.takeIf { !me.main }
    val model = viewModel(key = "profile:" + me?.key) { ProfileModel(api, asKey) }
    LaunchedEffect(model) { if (me != null) model.start() }
    return model.editor
}

/** Settings' identity actions: they add an identity to the running node. */
private fun adding(node: NodeController) = object : IdentityActions {
    override suspend fun create(file: ParcelFileDescriptor, passphrase: String?): Result<NewIdentity> =
        node.addNewIdentity(file, passphrase)

    override suspend fun fromWords(words: String, file: ParcelFileDescriptor?, passphrase: String?): Result<Identity> =
        node.addIdentityFromWords(words, file, passphrase)

    override suspend fun fromFile(file: ParcelFileDescriptor, passphrase: String?): Result<Identity> =
        node.addIdentityFromKeyFile(file, passphrase)
}

/**
 * Add an identity, full screen: the choice, the new identity's form or the form for one the user has, the new one's
 * words (shown once, in this screen's memory only), then its name (Skip, or Save).
 */
@Composable
fun AddIdentityFlow(nav: Navigator) {
    val services = LocalAppServices.current
    val actions = remember { adding(services.node) }
    AddIdentityPages(services.api, actions, onClose = { nav.back() })
}

/** What [AddIdentityPages] keeps while its screen is on the stack: the new identity's words, shown once. */
internal class AddIdentityVm : ViewModel() {
    var words by mutableStateOf<String?>(null)
}

/** [AddIdentityFlow]'s steps, with the node's [actions]; [onClose] leaves them. */
@Composable
internal fun AddIdentityPages(api: SznApi, actions: IdentityActions, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    // choice, new, have, words, name. The words are kept through a configuration change (the activity made again),
    // never saved: a process death after "new" shows "words gone".
    var step by rememberSaveable { mutableStateOf("choice") }
    val kept = viewModel { AddIdentityVm() }
    var fileName by rememberSaveable { mutableStateOf<String?>(null) }
    var key by rememberSaveable { mutableStateOf<String?>(null) }
    var fp by rememberSaveable { mutableStateOf("") }
    var name by rememberSaveable { mutableStateOf("") }
    var nameWas by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    fun made(identity: Identity) {
        key = identity.identity
        fp = identity.fingerprint
    }

    BackHandler {
        when (step) {
            "new", "have" -> step = "choice"
            "words", "name" -> {}
            else -> onClose()
        }
    }
    LaunchedEffect(step, key) {
        val k = key
        if (step == "name" && k != null) {
            api.get<Profile>("/api/profile" + asQuery(k)).getOrNull()?.name?.let {
                nameWas = it
                if (name.isEmpty()) name = it
            }
        }
    }
    Scaffold { padding ->
        Column(Modifier.padding(padding)) {
            when (step) {
                "choice" -> IdentityChoice(
                    title = stringResource(R.string.set_add_identity_title),
                    line = stringResource(R.string.set_add_identity_line),
                    onNew = { step = "new" },
                    onHave = { step = "have" },
                )
                "new" -> NewIdentityForm(actions, onBack = { step = "choice" }) { m, f ->
                    made(m.identity)
                    kept.words = m.words
                    fileName = f
                    step = "words"
                }
                "have" -> HaveIdentityForm(stringResource(R.string.set_add_identity_title), actions, onBack = { step = "choice" }) {
                    made(it)
                    step = "name"
                }
                "words" -> RecoveryWordsPage(kept.words, fileName) {
                    kept.words = null
                    step = "name"
                }
                else -> StepPage(buttons = {
                    StepButtons(
                        left = stringResource(R.string.setup_skip),
                        onLeft = { onClose() },
                        primary = stringResource(R.string.set_save),
                        enabled = name.isNotBlank() && name.trim() != nameWas,
                        busy = busy,
                        onPrimary = {
                            busy = true
                            error = null
                            scope.launch {
                                val r = api.post<JsonObject, ProfileBody>("/api/profile", ProfileBody(name = name.trim(), asKey = key))
                                busy = false
                                when (r) {
                                    is ApiResult.Ok -> onClose()
                                    is ApiResult.Failure -> error = r.message
                                }
                            }
                        },
                    )
                }) {
                    StepHeading(stringResource(R.string.set_name))
                    Fact(stringResource(R.string.set_identity), Fmt.groups(fp))
                    OutlinedTextField(
                        value = name,
                        onValueChange = { name = it },
                        label = { Text(stringResource(R.string.set_name)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ErrorLine(error)
                }
            }
        }
    }
}
