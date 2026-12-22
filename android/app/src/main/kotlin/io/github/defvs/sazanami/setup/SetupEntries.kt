package io.github.defvs.sazanami.setup

import android.os.ParcelFileDescriptor
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.getOrNull
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.api.isSetUp
import io.github.defvs.sazanami.backup.PickAgain
import io.github.defvs.sazanami.backup.RestoreReport
import io.github.defvs.sazanami.backup.SetupSteps
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.ffi.Identity
import io.github.defvs.sazanami.ffi.NewIdentity
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.settings.ErrorLine
import io.github.defvs.sazanami.settings.Follows
import io.github.defvs.sazanami.settings.LibraryAdd
import io.github.defvs.sazanami.settings.NoteLine
import io.github.defvs.sazanami.settings.ProfileEditor
import io.github.defvs.sazanami.settings.defaultDownloadPath
import io.github.defvs.sazanami.settings.rememberFolderPicker
import io.github.defvs.sazanami.settings.SettingsAnswer
import io.github.defvs.sazanami.settings.shownPath
import io.github.defvs.sazanami.settings.setDownloadDir
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/**
 * The first start's screens (ui-set; Permissions: platform; Rips: ui-dl), in the order: identity (new, with its
 * words, or one the user has), the node starting, name and download folder, Permissions, follow someone, the music
 * folder, then the Rips step. The flow ends with [Navigator.finishSetup]. After a restore (backup), the steps whose
 * content came back are left out ([SetupSteps]), and the music step lists the folders to pick again.
 */
fun EntryProviderScope<NavKey>.setupEntries(nav: Navigator) {
    entry<Route.SetupStart> { SetupStart(nav) }
    entry<Route.SetupNew> {
        val node = LocalAppServices.current.node
        SetupScaffold {
            NewIdentityForm(firstStart(node), onBack = { nav.back() }) { made, file ->
                SetupMemory.words = made.words
                SetupMemory.fileName = file
                nav.replace(Route.SetupWords)
            }
        }
    }
    entry<Route.SetupWords> {
        // The identity exists: no way back to the forms.
        BackHandler {}
        SetupScaffold {
            RecoveryWordsPage(SetupMemory.words, SetupMemory.fileName) {
                SetupMemory.clear()
                nav.replace(Route.SetupNode)
            }
        }
    }
    entry<Route.SetupHave> {
        val node = LocalAppServices.current.node
        SetupScaffold {
            HaveIdentityForm(stringResource(R.string.setup_your_identity), firstStart(node), onBack = { nav.back() }) {
                nav.replace(Route.SetupNode)
            }
        }
    }
    entry<Route.SetupNode> {
        BackHandler {}
        SetupScaffold { NodeStep(nav) }
    }
    entry<Route.SetupName> {
        BackHandler {}
        SetupScaffold { NameStep(nav) }
    }
    entry<Route.SetupFollow> { SetupScaffold { FollowStep(nav) } }
    entry<Route.SetupMusic> { SetupScaffold { MusicStep(nav) } }
}

/**
 * The new identity's words between the form and the words screen: in this process's memory only (a route or saved
 * state would write them to disk). A process killed in between loses them; the words screen then says so.
 */
internal object SetupMemory {
    var words: String? = null
    var fileName: String? = null

    fun clear() {
        words = null
        fileName = null
    }
}

/** The first start's identity actions: they set the node up. */
private fun firstStart(node: NodeController) = object : IdentityActions {
    override suspend fun create(file: ParcelFileDescriptor, passphrase: String?): Result<NewIdentity> =
        node.createIdentity(file, passphrase)

    override suspend fun fromWords(words: String, file: ParcelFileDescriptor?, passphrase: String?): Result<Identity> =
        node.restoreFromWords(words, file, passphrase)

    override suspend fun fromFile(file: ParcelFileDescriptor, passphrase: String?): Result<Identity> =
        node.restoreFromKeyFile(file, passphrase)
}

@Composable
private fun SetupScaffold(content: @Composable () -> Unit) {
    Scaffold { padding ->
        Box(Modifier.padding(padding)) { content() }
    }
}

@Composable
private fun SetupStart(nav: Navigator) {
    val state by LocalAppServices.current.node.state.collectAsStateWithLifecycle()
    // A node set up already (the app closed during the steps after the identity): go on from the node's start.
    LaunchedEffect(state.isSetUp) {
        if (state.isSetUp) nav.navigate(Route.SetupNode)
    }
    SetupScaffold {
        IdentityChoice(
            title = stringResource(R.string.setup_your_identity),
            line = stringResource(R.string.setup_identity_line),
            onNew = { nav.navigate(Route.SetupNew) },
            onHave = { nav.navigate(Route.SetupHave) },
        )
    }
}

/** The node starting: a spinner, or why it does not answer and "Try again". */
@Composable
private fun NodeStep(nav: Navigator) {
    val node = LocalAppServices.current.node
    val state by node.state.collectAsStateWithLifecycle()
    var tries by remember { mutableIntStateOf(0) }
    LaunchedEffect(tries) {
        node.start()
        node.awaitStarted()
    }
    val backups = LocalAppServices.current.backup
    LaunchedEffect(state) {
        if (state !is NodeState.Running) return@LaunchedEffect
        // The restore step: the identity came back from its words or root key file (the key is in hand), or the
        // file Android's backup brought back is this identity's (one of another identity is dropped).
        val restore = backups.held() || (backups.broughtBackPath != null && backups.loadBroughtBack().isSuccess)
        backups.setupSteps = null
        nav.replace(if (restore) Route.SetupRestore else Route.SetupName)
    }
    val failed = state as? NodeState.Failed
    StepPage(buttons = if (failed != null || state is NodeState.Stopped) {
        {
            Spacer(Modifier.weight(1f))
            Button(onClick = { tries++ }) { Text(stringResource(R.string.setup_try_again)) }
        }
    } else {
        null
    }) {
        StepHeading(stringResource(R.string.setup_starting))
        if (failed == null && state !is NodeState.Stopped) {
            CircularProgressIndicator()
        } else {
            ErrorLine(stringResource(R.string.setup_node_no_answer))
            if (failed != null) NoteLine(failed.message)
        }
    }
}

/** The name step's profile editor, read from the node; a name typed stays through a rotation. */
@Composable
internal fun rememberSetupProfile(api: SznApi): ProfileEditor {
    val profile = remember { ProfileEditor(api, null) }
    // The editor is made again after a rotation and reads the node's name again: the name typed goes back over it.
    var typed by rememberSaveable { mutableStateOf<String?>(null) }
    LaunchedEffect(profile) {
        profile.load()
        typed?.let { profile.name = it }
        snapshotFlow { profile.name }.drop(1).collect { typed = it }
    }
    return profile
}

/** Name, picture and download folder. */
@Composable
private fun NameStep(nav: Navigator) {
    val services = LocalAppServices.current
    val api = services.api
    val scope = rememberCoroutineScope()
    val profile = rememberSetupProfile(api)
    var folder by rememberSaveable { mutableStateOf<String?>(null) }
    // The node's download folder now, shown until another is picked (as the desktop's field).
    var dirWas by rememberSaveable { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        if (dirWas == null) dirWas = api.get<SettingsAnswer>("/api/settings").getOrNull()?.downloadDir
    }
    val pick = rememberFolderPicker { r ->
        r.onSuccess { folder = it; error = null }.onFailure { error = it.message }
    }
    StepPage(buttons = {
        StepButtons(
            left = stringResource(R.string.setup_skip),
            onLeft = { nav.nextSetupStep(services.backup.setupSteps, Route.SetupName) },
            primary = stringResource(R.string.setup_continue),
            busy = busy,
            onPrimary = {
                busy = true
                error = null
                scope.launch {
                    var fail = profile.save()
                    val f = folder
                    if (fail == null && f != null && f != dirWas) fail = (setDownloadDir(api, f) as? ApiResult.Failure)?.message
                    busy = false
                    if (fail == null) nav.nextSetupStep(services.backup.setupSteps, Route.SetupName) else error = fail
                }
            },
        )
    }) {
        StepHeading(stringResource(R.string.setup_name_title))
        profile.Fields(withAbout = false)
        PickedFolder(
            label = stringResource(R.string.setup_download_folder),
            path = folder ?: dirWas,
            onPick = { pick(defaultDownloadPath().substringBeforeLast('/')) },
        )
        ErrorLine(error)
    }
}

/** A folder field: the path, or "Not chosen", and Browse…. */
@Composable
private fun PickedFolder(label: String, path: String?, onPick: () -> Unit) {
    PickedField(
        label = label,
        value = path?.let { shownPath(it) }.orEmpty(),
        button = stringResource(R.string.setup_browse),
        onPick = onPick,
        placeholder = stringResource(R.string.setup_not_chosen),
    )
}

/** Follow someone by link or key; those followed already, in the node's order. */
@Composable
private fun FollowStep(nav: Navigator) {
    val services = LocalAppServices.current
    val api = services.api
    val scope = rememberCoroutineScope()
    var text by rememberSaveable { mutableStateOf("") }
    var followed by rememberSaveable { mutableStateOf(listOf<String>()) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        Follows.list(api).getOrNull()?.let { a -> followed = a.following.map { it.display } }
    }
    val follow = {
        val t = text.trim()
        if (t.isNotEmpty() && !busy) {
            busy = true
            error = null
            scope.launch {
                when (val r = Follows.follow(api, t)) {
                    is ApiResult.Ok -> {
                        text = ""
                        val all = Follows.list(api).getOrNull()?.following.orEmpty()
                        followed = all.map { it.display }
                    }
                    is ApiResult.Failure -> error = r.message
                }
                busy = false
            }
        }
    }
    StepPage(buttons = {
        Spacer(Modifier.weight(1f))
        Button(onClick = { nav.nextSetupStep(services.backup.setupSteps, Route.SetupFollow) }) {
            Text(stringResource(if (followed.isEmpty()) R.string.setup_skip else R.string.setup_continue))
        }
    }) {
        StepHeading(stringResource(R.string.setup_follow_title))
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = text,
                onValueChange = { text = it; error = null },
                placeholder = { Text(stringResource(R.string.setup_follow_hint)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go, autoCorrectEnabled = false),
                keyboardActions = KeyboardActions(onGo = { follow() }),
                modifier = Modifier.weight(1f),
            )
            FilledTonalButton(onClick = follow, enabled = text.isNotBlank() && !busy) {
                Text(stringResource(R.string.setup_follow))
            }
        }
        if (followed.isNotEmpty()) Fact(stringResource(R.string.setup_following), followed.joinToString(", "))
        ErrorLine(error)
    }
}

/** The music folder, shared or not; after a restore with folders to pick again, those folders. */
@Composable
private fun MusicStep(nav: Navigator) {
    val services = LocalAppServices.current
    val report by services.backup.lastRestore.collectAsStateWithLifecycle()
    val r = report
    if (services.backup.setupSteps?.pickAgain == true && r != null) {
        PickAgainStep(nav, r)
        return
    }
    val api = services.api
    val scope = rememberCoroutineScope()
    var folder by rememberSaveable { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val pick = rememberFolderPicker { r ->
        r.onSuccess { folder = it; error = null }.onFailure { error = it.message }
    }
    val add = { shared: Boolean ->
        val f = folder
        if (f != null) {
            busy = true
            error = null
            scope.launch {
                val r = api.post<JsonObject, LibraryAdd>("/api/library/add", LibraryAdd(f, shared, emptyList(), scan = true))
                busy = false
                when (r) {
                    is ApiResult.Ok -> nav.navigate(Route.SetupRips)
                    is ApiResult.Failure -> error = r.message
                }
            }
        }
    }
    StepPage(buttons = {
        Spacer(Modifier.weight(1f))
        TextButton(onClick = { nav.finishSetup() }, enabled = !busy) { Text(stringResource(R.string.setup_skip)) }
    }) {
        StepHeading(stringResource(R.string.setup_music_title))
        PickedField(
            label = stringResource(R.string.setup_music_folder),
            value = folder?.let { shownPath(it) }.orEmpty(),
            button = stringResource(R.string.setup_browse),
            onPick = { pick(defaultDownloadPath().substringBeforeLast('/')) },
            placeholder = stringResource(R.string.setup_not_chosen),
        )
        val f = folder
        if (f != null) {
            NoteLine(stringResource(R.string.setup_share_line))
            Text(
                stringResource(R.string.setup_share_question, shownPath(f)),
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Bold,
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                if (busy) CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                OutlinedButton(onClick = { add(false) }, enabled = !busy) { Text(stringResource(R.string.setup_dont_share)) }
                Button(onClick = { add(true) }, enabled = !busy) { Text(stringResource(R.string.setup_share)) }
            }
        }
        ErrorLine(error)
    }
}

/**
 * After a restore: the backup's folders to pick again (a folder grant does not come back with a new install), then the
 * tabs (the rips in them were signed before).
 */
@Composable
private fun PickAgainStep(nav: Navigator, r: RestoreReport) {
    val left = r.toPick.size + r.settingsToPick.size
    val first = rememberSaveable { left }
    StepPage(buttons = {
        Spacer(Modifier.weight(1f))
        if (left < first) {
            Button(onClick = { nav.finishSetup() }) { Text(stringResource(R.string.setup_continue)) }
        } else {
            TextButton(onClick = { nav.finishSetup() }) { Text(stringResource(R.string.setup_skip)) }
        }
    }) {
        StepHeading(stringResource(R.string.bak_folders_pick))
        PickAgain(r, inStep = true)
    }
}

/** Goes on from the first start's step [from]: to the next one that shows ([steps]; null: every one), else the tabs. */
fun Navigator.nextSetupStep(steps: SetupSteps?, from: Route) {
    val next = (steps ?: SetupSteps.ALL).after(from)
    if (next == null) finishSetup() else navigate(next)
}
