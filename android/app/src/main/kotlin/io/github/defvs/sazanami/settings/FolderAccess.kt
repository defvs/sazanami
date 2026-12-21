package io.github.defvs.sazanami.settings

import android.os.Environment
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.storage.FolderGrants
import io.github.defvs.sazanami.storage.Pickers
import kotlinx.serialization.json.JsonObject

/**
 * Android's folder picker over the storage package's grants (docs/android/storage.md). Call the answer with the path
 * the picker should open at (or null); [onPicked] gets the folder's device path once its grant is kept and the folder
 * mounted, or why it cannot be used. Nothing happens when the user backs out.
 */
@Composable
fun rememberFolderPicker(onPicked: (Result<String>) -> Unit): (String?) -> Unit {
    // The grants are read when the picker opens and answers, not while drawing: a page drawn outside the app's shell (a
    // test's) has no app services.
    val context = LocalContext.current
    val picked by rememberUpdatedState(onPicked)
    val launcher = rememberLauncherForActivityResult(Pickers.folder) { uri ->
        if (uri != null) picked(AppServices.of(context).folders.accept(uri).map { it.path })
    }
    return { path -> launcher.launch(path?.let { AppServices.of(context).folders.initialUri(it) }) }
}

/** Whether a node folder lies on the device's shared storage or an SD card and no working grant covers it. */
fun FolderGrants.needsAccess(path: String): Boolean = initialUri(path) != null && covering(path) == null

/** The shared storage's Music folder + "Sazanami": where the picker opens for the download folder. */
fun defaultDownloadPath(): String =
    Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC).absolutePath + "/Sazanami"

/** Sets the node's download folder (`download_dir`); the daemon's refusal as the failure. */
suspend fun setDownloadDir(api: SznApi, path: String): ApiResult<JsonObject> =
    api.post<JsonObject, Map<String, String>>("/api/settings", mapOf("download_dir" to path))
