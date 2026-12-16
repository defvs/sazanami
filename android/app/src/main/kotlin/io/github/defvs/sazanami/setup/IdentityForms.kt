package io.github.defvs.sazanami.setup

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.ffi.Identity
import io.github.defvs.sazanami.ffi.NewIdentity
import io.github.defvs.sazanami.ffi.rootKeyFileLocked
import io.github.defvs.sazanami.settings.ErrorLine
import io.github.defvs.sazanami.settings.NoteLine
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

// The identity forms of the first start and of Settings, "Add an identity": the choice, a new identity, an existing
// one from its words or its root key file, and the recovery words shown once. The words and passphrases live only
// in these screens' memory (never in routes, saved state or logs).

/** The root key file's suggested name. */
const val ROOT_KEY_FILE_NAME = "sazanami-root.key"

/** What the node does with a form's answers: set itself up (first start) or add an identity (Settings). */
interface IdentityActions {
    suspend fun create(file: ParcelFileDescriptor, passphrase: String?): Result<NewIdentity>
    suspend fun fromWords(words: String, file: ParcelFileDescriptor?, passphrase: String?): Result<Identity>
    suspend fun fromFile(file: ParcelFileDescriptor, passphrase: String?): Result<Identity>
}

/** A page of the setup: a scrolling column of at most 560 dp, its buttons at the bottom. */
@Composable
fun StepPage(
    modifier: Modifier = Modifier,
    buttons: (@Composable RowScope.() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier
            .fillMaxSize()
            .imePadding(),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(
            Modifier
                .weight(1f)
                .widthIn(max = 560.dp)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
            content = content,
        )
        if (buttons != null) {
            Row(
                Modifier
                    .widthIn(max = 560.dp)
                    .fillMaxWidth()
                    .padding(horizontal = 24.dp, vertical = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) { buttons() }
        }
    }
}

/** A step's heading and its line. */
@Composable
fun StepHeading(title: String, line: String? = null) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, style = MaterialTheme.typography.headlineSmall)
        if (line != null) NoteLine(line)
    }
}

/** A label and its value, on two lines. */
@Composable
fun Fact(label: String, value: String) {
    Column {
        Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.bodyLarge)
    }
}

/** The choice: a new identity or one the user has. */
@Composable
fun IdentityChoice(title: String, line: String, onNew: () -> Unit, onHave: () -> Unit) {
    Column(
        Modifier
            .fillMaxSize()
            .padding(24.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(title, style = MaterialTheme.typography.headlineMedium, textAlign = TextAlign.Center)
        Spacer(Modifier.height(12.dp))
        Text(
            line,
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.widthIn(max = 420.dp),
        )
        Spacer(Modifier.height(32.dp))
        Button(onClick = onNew, modifier = Modifier.widthIn(min = 240.dp)) {
            Text(stringResource(R.string.setup_new_identity))
        }
        Spacer(Modifier.height(8.dp))
        OutlinedButton(onClick = onHave, modifier = Modifier.widthIn(min = 240.dp)) {
            Text(stringResource(R.string.setup_have_one))
        }
    }
}

/** Android's save picker for the root key file, opening in Documents. */
@Composable
fun rememberSaveKeyFile(onPicked: (Uri) -> Unit): () -> Unit {
    val picked by rememberUpdatedState(onPicked)
    val launcher = rememberLauncherForActivityResult(
        object : ActivityResultContracts.CreateDocument("application/octet-stream") {
            override fun createIntent(context: Context, input: String): Intent =
                super.createIntent(context, input).putExtra(DocumentsContract.EXTRA_INITIAL_URI, documentsUri())
        },
    ) { uri -> if (uri != null) picked(uri) }
    return { launcher.launch(ROOT_KEY_FILE_NAME) }
}

/** Android's open picker for a root key file (any type: the file has none of its own), opening in Documents. */
@Composable
fun rememberOpenKeyFile(onPicked: (Uri) -> Unit): () -> Unit {
    val picked by rememberUpdatedState(onPicked)
    val launcher = rememberLauncherForActivityResult(
        object : ActivityResultContracts.OpenDocument() {
            override fun createIntent(context: Context, input: Array<String>): Intent =
                super.createIntent(context, input).putExtra(DocumentsContract.EXTRA_INITIAL_URI, documentsUri())
        },
    ) { uri -> if (uri != null) picked(uri) }
    return { launcher.launch(arrayOf("*/*")) }
}

private fun documentsUri(): Uri =
    DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:Documents")

/** A picked document's name, as the picker showed it. */
fun displayName(context: Context, uri: Uri): String =
    runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }.getOrNull() ?: uri.lastPathSegment.orEmpty()

/** Opens a picked document: "r" to read, "w" to write (truncated when the provider can). */
fun openDocument(context: Context, uri: Uri, mode: String): ParcelFileDescriptor {
    val cr = context.contentResolver
    val fd = if (mode == "w") runCatching { cr.openFileDescriptor(uri, "wt") }.getOrNull() ?: cr.openFileDescriptor(uri, "w")
    else cr.openFileDescriptor(uri, mode)
    return fd ?: error("the document cannot be opened")
}

/** Whether a picked root key file has a passphrase (null: it cannot be read). */
suspend fun keyFileLocked(context: Context, uri: Uri): Result<Boolean> = withContext(Dispatchers.IO) {
    runCatching { rootKeyFileLocked(openDocument(context, uri, "r").detachFd()) }
}

/** A read-only field for a picked file or folder, with its picker button. */
@Composable
fun PickedField(label: String, value: String, button: String, onPick: () -> Unit, placeholder: String? = null) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(
            value = value,
            onValueChange = {},
            readOnly = true,
            singleLine = true,
            label = { Text(label) },
            placeholder = placeholder?.let { { Text(it) } },
            modifier = Modifier.weight(1f),
        )
        OutlinedButton(onClick = onPick) { Text(button) }
    }
}

/** A passphrase field. */
@Composable
fun PassphraseField(value: String, onChange: (String) -> Unit, label: String, enabled: Boolean = true) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        singleLine = true,
        enabled = enabled,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
        modifier = Modifier.fillMaxWidth(),
    )
}

/** A step's buttons: [left] on the left (Back or Skip), the primary one on the right. */
@Composable
fun StepButtons(
    left: String?,
    onLeft: () -> Unit,
    primary: String,
    onPrimary: () -> Unit,
    enabled: Boolean = true,
    busy: Boolean = false,
) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        if (left != null) TextButton(onClick = onLeft, enabled = !busy) { Text(left) }
        Spacer(Modifier.weight(1f))
        if (busy) CircularProgressIndicator(Modifier.size(24.dp).padding(end = 8.dp), strokeWidth = 2.dp)
        Button(onClick = onPrimary, enabled = enabled && !busy) { Text(primary) }
    }
}

/**
 * A new identity: where its root key file goes, and an optional passphrase. [onMade] gets the new identity, its
 * words and the file's name.
 */
@Composable
fun NewIdentityForm(
    actions: IdentityActions,
    onBack: () -> Unit,
    onMade: (NewIdentity, String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var file by rememberSaveable { mutableStateOf<Uri?>(null) }
    var fileName by rememberSaveable { mutableStateOf("") }
    var pass by remember { mutableStateOf("") }
    var again by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val pick = rememberSaveKeyFile { uri ->
        file = uri
        fileName = displayName(context, uri)
        error = null
    }
    val differ = stringResource(R.string.setup_passphrases_differ)
    StepPage(buttons = {
        StepButtons(
            left = stringResource(R.string.setup_back),
            onLeft = {
                pass = ""
                again = ""
                onBack()
            },
            primary = stringResource(R.string.setup_create),
            enabled = file != null,
            busy = busy,
            onPrimary = {
                val f = file ?: return@StepButtons
                if (pass != again) {
                    error = differ
                    return@StepButtons
                }
                busy = true
                error = null
                scope.launch {
                    val r = runCatching { openDocument(context, f, "w") }
                        .fold({ actions.create(it, pass) }, { Result.failure(it) })
                    busy = false
                    r.onSuccess {
                        pass = ""
                        again = ""
                        onMade(it, fileName)
                    }.onFailure { error = it.message }
                }
            },
        )
    }) {
        StepHeading(stringResource(R.string.setup_new_identity))
        PickedField(
            label = stringResource(R.string.setup_root_key_file),
            value = fileName,
            button = stringResource(R.string.setup_browse),
            onPick = pick,
        )
        PassphraseField(pass, { pass = it; error = null }, stringResource(R.string.setup_passphrase_optional))
        PassphraseField(again, { again = it; error = null }, stringResource(R.string.setup_again), enabled = pass.isNotEmpty() || again.isNotEmpty())
        ErrorLine(error)
    }
}

/** An identity the user has: from its recovery words or its root key file. */
@Composable
fun HaveIdentityForm(
    title: String,
    actions: IdentityActions,
    onBack: () -> Unit,
    onDone: (Identity) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var fromFile by rememberSaveable { mutableStateOf(false) }
    var words by remember { mutableStateOf("") }
    var file by rememberSaveable { mutableStateOf<Uri?>(null) }
    var fileName by rememberSaveable { mutableStateOf("") }
    var locked by rememberSaveable { mutableStateOf<Boolean?>(null) }
    var pass by remember { mutableStateOf("") }
    var again by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val clear = {
        words = ""
        pass = ""
        again = ""
    }
    val pickSave = rememberSaveKeyFile { uri ->
        file = uri
        fileName = displayName(context, uri)
        error = null
    }
    val pickOpen = rememberOpenKeyFile { uri ->
        file = uri
        fileName = displayName(context, uri)
        locked = null
        error = null
        scope.launch {
            keyFileLocked(context, uri).onSuccess { locked = it }.onFailure { error = it.message }
        }
    }
    val differ = stringResource(R.string.setup_passphrases_differ)
    val wordCount = words.trim().split(Regex("\\s+")).count { it.isNotEmpty() }
    val ready = if (fromFile) file != null && locked != null && (locked == false || pass.isNotEmpty()) else wordCount == 24
    StepPage(buttons = {
        StepButtons(
            left = stringResource(R.string.setup_back),
            onLeft = {
                clear()
                onBack()
            },
            primary = stringResource(if (fromFile) R.string.setup_continue else R.string.setup_restore),
            enabled = ready,
            busy = busy,
            onPrimary = {
                if (!fromFile && file != null && pass != again) {
                    error = differ
                    return@StepButtons
                }
                busy = true
                error = null
                scope.launch {
                    val r = runCatching {
                        if (fromFile) {
                            openDocument(context, file!!, "r")
                        } else {
                            file?.let { openDocument(context, it, "w") }
                        }
                    }.fold({ fd ->
                        if (fromFile) actions.fromFile(fd!!, pass) else actions.fromWords(words.trim(), fd, pass)
                    }, { Result.failure(it) })
                    busy = false
                    r.onSuccess {
                        clear()
                        onDone(it)
                    }.onFailure { error = it.message }
                }
            },
        )
    }) {
        StepHeading(title)
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            SegmentedButton(
                selected = !fromFile,
                onClick = {
                    if (fromFile) {
                        fromFile = false
                        file = null
                        fileName = ""
                        pass = ""
                        error = null
                    }
                },
                shape = SegmentedButtonDefaults.itemShape(0, 2),
            ) { Text(stringResource(R.string.setup_recovery_words)) }
            SegmentedButton(
                selected = fromFile,
                onClick = {
                    if (!fromFile) {
                        fromFile = true
                        file = null
                        fileName = ""
                        locked = null
                        pass = ""
                        again = ""
                        error = null
                    }
                },
                shape = SegmentedButtonDefaults.itemShape(1, 2),
            ) { Text(stringResource(R.string.setup_root_key_file)) }
        }
        if (!fromFile) {
            OutlinedTextField(
                value = words,
                onValueChange = { words = it; error = null },
                label = { Text(stringResource(R.string.setup_recovery_words)) },
                supportingText = { Text(stringResource(R.string.setup_words_count, wordCount)) },
                minLines = 4,
                textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
                // A password keyboard: no suggestions, no learning, no capitals.
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Password,
                    capitalization = KeyboardCapitalization.None,
                    autoCorrectEnabled = false,
                ),
                modifier = Modifier.fillMaxWidth(),
            )
            PickedField(
                label = stringResource(R.string.setup_root_key_file_save),
                value = fileName,
                button = stringResource(R.string.setup_browse),
                onPick = pickSave,
                placeholder = stringResource(R.string.setup_not_saved),
            )
            if (file != null) {
                PassphraseField(pass, { pass = it; error = null }, stringResource(R.string.setup_passphrase_optional))
                PassphraseField(again, { again = it; error = null }, stringResource(R.string.setup_again), enabled = pass.isNotEmpty() || again.isNotEmpty())
            }
        } else {
            PickedField(
                label = stringResource(R.string.setup_root_key_file),
                value = fileName,
                button = stringResource(R.string.setup_browse),
                onPick = pickOpen,
            )
            if (locked == true) PassphraseField(pass, { pass = it; error = null }, stringResource(R.string.setup_passphrase))
        }
        ErrorLine(error)
    }
}

/** The 24 recovery words, numbered, in two columns filled top to bottom. */
@Composable
fun WordsGrid(words: List<String>) {
    val half = (words.size + 1) / 2
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        listOf(words.take(half), words.drop(half)).forEachIndexed { col, list ->
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                list.forEachIndexed { i, w ->
                    val n = col * half + i + 1
                    Row {
                        Text(
                            "$n".padStart(2),
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            style = MaterialTheme.typography.bodyLarge,
                        )
                        Spacer(Modifier.size(8.dp))
                        Text(w, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }
    }
}

/** The new identity's recovery words, shown once. */
@Composable
fun RecoveryWordsPage(words: String?, fileName: String?, onContinue: () -> Unit) {
    StepPage(buttons = {
        StepButtons(left = null, onLeft = {}, primary = stringResource(R.string.setup_continue), onPrimary = onContinue)
    }) {
        StepHeading(stringResource(R.string.setup_words_title), stringResource(R.string.setup_words_line))
        if (words != null) {
            WordsGrid(words.split(' ').filter { it.isNotEmpty() })
        } else {
            ErrorLine(stringResource(R.string.setup_words_gone))
        }
        if (!fileName.isNullOrEmpty()) Fact(stringResource(R.string.setup_root_key_file), fileName)
        NoteLine(stringResource(R.string.setup_words_keep_file))
    }
}
