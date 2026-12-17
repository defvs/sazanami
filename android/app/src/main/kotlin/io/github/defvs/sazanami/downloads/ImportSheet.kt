package io.github.defvs.sazanami.downloads

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderZip
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.graphics.drawable.toDrawable
import io.github.defvs.sazanami.R
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.core.LocalAppServices
import io.github.defvs.sazanami.nav.Navigator
import io.github.defvs.sazanami.nav.Route
import io.github.defvs.sazanami.review.ImportPost
import io.github.defvs.sazanami.review.ImportStarted
import io.github.defvs.sazanami.storage.Picked
import io.github.defvs.sazanami.storage.Pickers
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** A picked document's name, for messages ("Download/Rips/X" for a folder of shared storage, else its name). */
fun pickedName(context: Context, uri: Uri): String = runCatching {
    if (DocumentsContract.isTreeUri(uri)) {
        val doc = DocumentsContract.getTreeDocumentId(uri)
        doc.substringAfter(':').ifEmpty { doc }
    } else {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }
}.getOrNull() ?: uri.lastPathSegment.orEmpty()

/**
 * Import: a folder or a ZIP, picked with the system's pickers, opened as an import (`POST /api/import`) whose review
 * replaces this sheet. A sheet over the screen it was opened from (the entry is a dialog with no look of its own).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ImportSheet(nav: Navigator) {
    val services = LocalAppServices.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var opening by remember { mutableStateOf<String?>(null) }
    var failed by remember { mutableStateOf<Pair<String, String>?>(null) }
    // Kept running over the system pickers, for the import that follows.
    HoldNode("import-sheet")

    // The dialog this entry is shown in: no dim of its own (the sheet has its scrim).
    val view = LocalView.current
    SideEffect {
        (view.parent as? DialogWindowProvider)?.window?.let {
            it.setDimAmount(0f)
            it.setBackgroundDrawable(android.graphics.Color.TRANSPARENT.toDrawable())
        }
    }

    // The picked folder (granted) or ZIP (mounted read only while the app runs) is read where it is.
    fun open(uri: Uri, mount: (Uri) -> Result<String>) {
        val name = pickedName(context, uri)
        opening = name
        scope.launch {
            val path = withContext(Dispatchers.IO) { mount(uri) }.getOrElse {
                opening = null
                failed = name to it.message.orEmpty()
                return@launch
            }
            when (val r = services.api.post<ImportStarted, ImportPost>("/api/import", ImportPost(path = path))) {
                is ApiResult.Ok -> nav.replace(Route.Review(r.value.key))
                is ApiResult.Failure -> {
                    opening = null
                    failed = name to r.message
                }
            }
        }
    }

    val folder = rememberLauncherForActivityResult(Pickers.folder) { uri ->
        if (uri != null) open(uri) { PickedImports.folder(context, services.folders, it) }
    }
    val zip = rememberLauncherForActivityResult(Pickers.zip) { uri ->
        if (uri != null) open(uri) { doc -> runCatching { Picked.zip(context, doc).also { PickedImports.zip(it, doc) } } }
    }

    val f = failed
    if (f != null) {
        AlertDialog(
            onDismissRequest = { nav.back() },
            title = { Text(stringResource(R.string.imp_failed, f.first)) },
            text = { Text(f.second) },
            confirmButton = { TextButton(onClick = { nav.back() }) { Text(stringResource(R.string.imp_ok)) } },
            modifier = Modifier.testTag("import-error"),
        )
        return
    }
    ModalBottomSheet(onDismissRequest = { nav.back() }, sheetState = sheet) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 16.dp).testTag("import-sheet")) {
            Text(
                stringResource(R.string.imp_title),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
            val busy = opening
            if (busy != null) {
                Text(
                    stringResource(R.string.imp_reading, busy),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
                LinearProgressIndicator(Modifier.fillMaxWidth().padding(16.dp))
            } else {
                val colors = ListItemDefaults.colors(containerColor = Color.Transparent)
                ListItem(
                    colors = colors,
                    leadingContent = { Icon(Icons.Filled.Folder, contentDescription = null) },
                    headlineContent = { Text(stringResource(R.string.imp_folder)) },
                    supportingContent = { Text(stringResource(R.string.imp_folder_sub)) },
                    modifier = Modifier.clickable { folder.launch(services.folders.initialUri(PickedImports.primary(context) + "/Download")) }.testTag("import-folder"),
                )
                ListItem(
                    colors = colors,
                    leadingContent = { Icon(Icons.Filled.FolderZip, contentDescription = null) },
                    headlineContent = { Text(stringResource(R.string.imp_zip)) },
                    supportingContent = { Text(stringResource(R.string.imp_zip_sub)) },
                    modifier = Modifier.clickable { zip.launch(Pickers.ZIP_TYPES) }.testTag("import-zip"),
                )
            }
        }
    }
}
