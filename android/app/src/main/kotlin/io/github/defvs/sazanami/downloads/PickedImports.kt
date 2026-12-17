package io.github.defvs.sazanami.downloads

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.review.LibraryView
import io.github.defvs.sazanami.storage.FolderGrants
import io.github.defvs.sazanami.storage.StoragePaths
import java.util.concurrent.ConcurrentHashMap

/**
 * What this area keeps of the folders and ZIPs picked for imports (docs/android/storage.md): the grants an import
 * made, given back when the import ends outside the library, and where each ZIP picked alone really is, so that its
 * review can offer the folder holding it.
 */
object PickedImports {
    /** Where the storage layer mounts a document picked alone (`/szn-picked/<random>/<name>`). */
    const val PICKED = "/szn-picked/"

    /** Folder grants made for an import, by path: no other of the node's folders needed them. */
    private val made: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /** Each picked ZIP's document, by the path it is mounted at (both last until the app is closed). */
    private val zips = ConcurrentHashMap<String, Uri>()

    /** Whether [path] is, or is in, a document picked alone. */
    fun isPicked(path: String): Boolean = path.startsWith(PICKED)

    /** The shared storage folder (`/storage/emulated/0`). */
    fun primary(context: Context): String = StoragePaths.volumes(context)[StoragePaths.PRIMARY].orEmpty()

    /**
     * A folder picked to import: its path for `POST /api/import`. A folder a grant already covers (inside the
     * library or the download folder) needs none of its own; otherwise it is granted, and the grant noted.
     */
    fun folder(context: Context, folders: FolderGrants, tree: Uri): Result<String> {
        val path = runCatching {
            StoragePaths.pathOf(DocumentsContract.getTreeDocumentId(tree), StoragePaths.volumes(context))
        }.getOrNull()
        if (path != null && folders.covering(path) != null) return Result.success(path)
        return folders.accept(tree).map { g ->
            made += g.path
            g.path
        }
    }

    /** Notes where a ZIP mounted at [path] came from. */
    fun zip(path: String, doc: Uri) {
        zips[path] = doc
    }

    /** The device path of a picked ZIP, when its provider names it (the device's storage), else null. */
    fun zipPath(context: Context, path: String): String? {
        val doc = zips[path]?.takeIf { it.authority == StoragePaths.AUTHORITY } ?: return null
        return runCatching { StoragePaths.pathOf(DocumentsContract.getDocumentId(doc), StoragePaths.volumes(context)) }.getOrNull()
    }

    /**
     * Whether the system's folder picker refuses [dir] (docs/android/storage.md, Limits): the top of a volume, and
     * shared storage's `Download` and `Android`. A ZIP loose there cannot have its folder added to the library.
     */
    fun unpickable(context: Context, dir: String): Boolean {
        val volumes = StoragePaths.volumes(context)
        val id = StoragePaths.docIdOf(dir, volumes) ?: return false
        if (StoragePaths.isVolumeRoot(id)) return true
        val primary = volumes[StoragePaths.PRIMARY] ?: return false
        return dir.trimEnd('/') == "$primary/Download" || dir.trimEnd('/') == "$primary/Android"
    }

    /**
     * The folder picked to hold a ZIP picked alone ([zipAt], from [zipPath], when known), granted: its path for
     * `POST /api/library/add`, or a message when the ZIP is not in it.
     */
    fun holder(context: Context, folders: FolderGrants, tree: Uri, zipAt: String?, notIn: (String) -> String): Result<String> {
        val path = runCatching {
            StoragePaths.pathOf(DocumentsContract.getTreeDocumentId(tree), StoragePaths.volumes(context))
        }.getOrNull()
        if (zipAt != null && path != null && !zipAt.startsWith("$path/")) return Result.failure(Exception(notIn(path)))
        if (path != null && folders.covering(path) != null) return Result.success(path)
        return folders.accept(tree).map { it.path }
    }

    /**
     * An import was signed or discarded: the grant made for its folder goes back unless the library now holds the
     * folder (the share box added it).
     */
    suspend fun ended(api: SznApi, folders: FolderGrants, path: String) {
        if (path !in made) return
        val lib = (api.get<LibraryView>("/api/library") as? ApiResult.Ok)?.value ?: return
        if (lib.folders.none { it.path == path }) folders.release(path)
        made -= path
    }
}

/** Whether [path] can be shown in the Files app: a folder a grant covers. */
fun canOpen(folders: FolderGrants, path: String?): Boolean = path != null && folders.covering(path) != null

/** Opens a granted folder in the system's file manager; false when no grant covers it or nothing opens it. */
fun openFolder(context: Context, folders: FolderGrants, path: String): Boolean {
    val grant = folders.covering(path) ?: return false
    val id = StoragePaths.docIdOf(path, StoragePaths.volumes(context)) ?: return false
    val uri = DocumentsContract.buildDocumentUriUsingTree(grant.uri, id)
    val intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, DocumentsContract.Document.MIME_TYPE_DIR)
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    return try {
        context.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }
}
