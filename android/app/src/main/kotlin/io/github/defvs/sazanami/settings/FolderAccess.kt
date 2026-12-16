package io.github.defvs.sazanami.settings

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import kotlinx.serialization.json.JsonObject

/**
 * The folders the user grants the app with Android's folder picker (SAF): a library folder, the download folder, a
 * group's folder. The node names a folder by its path on the device; this turns a picked tree into that path and
 * keeps the grant.
 *
 * TODO(vfs): this is a stand-in shaped after the storage package's `FolderGrants` (`accept`, `release`,
 * `initialUri`) and `Pickers.folder`, until vfs's work is merged; then [FolderAccess.of] returns an adapter over
 * `AppServices.folders` and this file's own implementation goes. Until then the node does not read the folders
 * through SAF, so a library folder added here is offline on a real phone.
 */
interface FolderAccess {
    /** Keeps the grant of a picked tree and answers the folder's path, or why it cannot be used. */
    fun accept(uri: Uri): Result<String>

    /** Gives up the grant that covers exactly [path] (a folder removed from the node). */
    fun release(path: String)

    /** Where the picker opens to show [path], when it can say. */
    fun initialUri(path: String): Uri?

    companion object {
        /** The app's folder access. */
        fun of(context: Context): FolderAccess = TreeFolderAccess(context.applicationContext)
    }
}

/**
 * The file path of an ExternalStorageProvider document ID: `primary:Music/Rips` under [primary] (the shared
 * storage's path), `<volume>:X` under `/storage/<volume>`; null for an ID without a volume.
 */
internal fun treeDocPath(docId: String, primary: String): String? {
    val i = docId.indexOf(':')
    if (i <= 0) return null
    val root = docId.substring(0, i)
    val rel = docId.substring(i + 1).trim('/')
    val base = if (root == "primary") primary.trimEnd('/') else "/storage/$root"
    return if (rel.isEmpty()) base else "$base/$rel"
}

/** The stand-in: persistable tree grants and the ExternalStorageProvider's document IDs (`primary:Music/Rips`). */
private class TreeFolderAccess(private val context: Context) : FolderAccess {
    override fun accept(uri: Uri): Result<String> {
        if (uri.authority != EXTERNAL) {
            return Result.failure(IllegalArgumentException("Pick a folder on the phone's storage or an SD card."))
        }
        val docId = DocumentsContract.getTreeDocumentId(uri)
        if (docId.substringAfter(':', "").trim('/').isEmpty()) {
            return Result.failure(IllegalArgumentException("Pick a folder, not the whole storage."))
        }
        val path = pathOf(docId) ?: return Result.failure(IllegalArgumentException("This folder cannot be used."))
        return runCatching {
            context.contentResolver.takePersistableUriPermission(
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
            )
            path
        }
    }

    override fun release(path: String) {
        val cr = context.contentResolver
        cr.persistedUriPermissions
            .filter { it.uri.authority == EXTERNAL && pathOf(DocumentsContract.getTreeDocumentId(it.uri)) == path }
            .forEach {
                try {
                    cr.releasePersistableUriPermission(
                        it.uri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                    )
                } catch (_: SecurityException) {
                    // Already released.
                }
            }
    }

    override fun initialUri(path: String): Uri? {
        val p = path.trimEnd('/')
        val base = primary()
        val id = when {
            p == base -> "primary:"
            p.startsWith("$base/") -> "primary:" + p.removePrefix("$base/")
            p.startsWith("/storage/") -> {
                val rest = p.removePrefix("/storage/")
                val vol = rest.substringBefore('/')
                "$vol:" + rest.substringAfter('/', "")
            }
            else -> return null
        }
        return DocumentsContract.buildDocumentUri(EXTERNAL, id)
    }

    private fun primary(): String = Environment.getExternalStorageDirectory().absolutePath.trimEnd('/')

    private fun pathOf(docId: String): String? = treeDocPath(docId, primary())

    companion object {
        const val EXTERNAL = "com.android.externalstorage.documents"
    }
}

/**
 * Android's folder picker. Call the answer with the path the picker should open at (or null); [onPicked] gets the
 * folder's path once its grant is kept, or why it cannot be used. Nothing happens when the user backs out.
 */
@Composable
fun rememberFolderPicker(onPicked: (Result<String>) -> Unit): (String?) -> Unit {
    val context = LocalContext.current
    val picked by rememberUpdatedState(onPicked)
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) picked(FolderAccess.of(context).accept(uri))
    }
    return { path -> launcher.launch(path?.let { FolderAccess.of(context).initialUri(it) }) }
}

/** The shared storage's Music folder + "Sazanami": where the picker opens for the download folder. */
fun defaultDownloadPath(): String =
    Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC).absolutePath + "/Sazanami"

/** Sets the node's download folder (`download_dir`); the daemon's refusal as the failure. */
suspend fun setDownloadDir(api: SznApi, path: String): ApiResult<JsonObject> =
    api.post<JsonObject, Map<String, String>>("/api/settings", mapOf("download_dir" to path))
