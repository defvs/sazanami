package io.github.defvs.sazanami.downloads

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * The storage this area needs: a folder to download into, a folder or a ZIP to import. Shaped like the vfs area's
 * `storage` package (FolderGrants, Pickers, Picked; docs/android/storage.md on the vfs branch), which replaces it.
 *
 * TODO(vfs): once vfs is merged, call `services.folders.accept/initialUri`, `Pickers.folder/zip` and
 * `Picked.zip` directly and delete [InterimStorage]. Until then the node reads and writes with plain file calls,
 * which reach the app's own folders only: [InterimStorage] copies a picked folder or ZIP into the app's files to
 * import it, and a download folder in shared storage takes its path, which downloads can write only once vfs lands.
 * A copy stays while it is a library folder (the review's share box adds it), so what was shared stays downloadable;
 * the others go at the next import after a day.
 */
interface DlStorage {
    /** Keeps access to a picked folder tree; its path as the node knows it, or a message for the user. */
    fun accept(uri: Uri): Result<String>

    /** Where a folder picker should open for a node path (a tree document URI), or null. */
    fun initialUri(path: String): Uri?

    /** A picked folder made readable by the node for an import: its path for `POST /api/import`. */
    suspend fun importFolder(uri: Uri): Result<String>

    /** A picked ZIP made readable by the node: its path for `POST /api/import`. */
    suspend fun importZip(uri: Uri): Result<String>

    /** Removes the import copies older than a day that are not, or do not hold, one of the [libraryFolders]. */
    suspend fun sweep(libraryFolders: Collection<String>)

    companion object {
        /** The volume shared storage is on (`/storage/emulated/0`). */
        const val PRIMARY = "/storage/emulated/0"

        /** The MIME types a ZIP may come with. */
        val ZIP_TYPES = arrayOf("application/zip", "application/x-zip-compressed", "application/x-zip")

        /** A folder picker whose grant can be kept (read and write). */
        val folderPicker = object : ActivityResultContracts.OpenDocumentTree() {
            override fun createIntent(context: Context, input: Uri?): Intent = super.createIntent(context, input)
                .addFlags(
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                        Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or Intent.FLAG_GRANT_PREFIX_URI_PERMISSION,
                )
        }

        /** A document picker for a ZIP: launch with [ZIP_TYPES]. */
        val zipPicker = ActivityResultContracts.OpenDocument()
    }
}

/** The storage this area uses. TODO(vfs): the vfs area's storage package. */
fun dlStorage(context: Context): DlStorage = InterimStorage(context.applicationContext)

/** TODO(vfs): the stand-in until the vfs area's storage package is merged (see [DlStorage]). */
class InterimStorage(private val context: Context) : DlStorage {
    private val externalStorage = "com.android.externalstorage.documents"

    override fun accept(uri: Uri): Result<String> = runCatching {
        if (uri.authority != externalStorage) error("Pick a folder of the phone's storage.")
        val id = DocumentsContract.getTreeDocumentId(uri)
        val path = pathOf(id) ?: error("This folder cannot be used.")
        context.contentResolver.takePersistableUriPermission(
            uri,
            Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
        )
        path
    }

    override fun initialUri(path: String): Uri? {
        val rel = path.removePrefix(DlStorage.PRIMARY).trim('/').takeIf { path.startsWith(DlStorage.PRIMARY) }
            ?: return null
        return DocumentsContract.buildDocumentUri(externalStorage, "primary:$rel")
    }

    override suspend fun importFolder(uri: Uri): Result<String> = withContext(Dispatchers.IO) {
        runCatching {
            val root = DocumentsContract.buildDocumentUriUsingTree(uri, DocumentsContract.getTreeDocumentId(uri))
            val name = displayName(root) ?: "folder"
            val into = File(freshDir(), safe(name))
            copyTree(uri, DocumentsContract.getTreeDocumentId(uri), into)
            into.path
        }
    }

    override suspend fun importZip(uri: Uri): Result<String> = withContext(Dispatchers.IO) {
        runCatching {
            val name = displayName(uri)?.let(::safe) ?: "picked.zip"
            // In a folder named after it: the review's share box offers the ZIP's folder, by its name.
            val dir = File(freshDir(), safe(name.substringBeforeLast('.').ifEmpty { name })).apply { mkdirs() }
            val into = File(dir, name)
            context.contentResolver.openInputStream(uri).use { i ->
                requireNotNull(i) { "This file cannot be read." }
                into.outputStream().use { o -> i.copyTo(o) }
            }
            into.path
        }
    }

    /** Where the import copies go: the app's files, not its cache, as a copy may become a library folder. */
    private val base: File get() = File(context.filesDir, "imports")

    /** A new folder for one import's copy. */
    private fun freshDir(): File = File(base, UUID.randomUUID().toString()).apply { mkdirs() }

    override suspend fun sweep(libraryFolders: Collection<String>) = withContext(Dispatchers.IO) {
        val old = System.currentTimeMillis() - 24 * 3600 * 1000L
        base.listFiles()
            ?.filter { d -> d.lastModified() < old && libraryFolders.none { it == d.path || it.startsWith(d.path + "/") } }
            ?.forEach { it.deleteRecursively() }
        Unit
    }

    private fun copyTree(tree: Uri, docId: String, into: File) {
        into.mkdirs()
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId)
        val cols = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
        )
        context.contentResolver.query(children, cols, null, null, null)?.use { c ->
            while (c.moveToNext()) {
                val id = c.getString(0)
                val name = safe(c.getString(1) ?: continue)
                if (name.startsWith(".")) continue
                if (c.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR) {
                    copyTree(tree, id, File(into, name))
                } else {
                    val doc = DocumentsContract.buildDocumentUriUsingTree(tree, id)
                    context.contentResolver.openInputStream(doc)?.use { i ->
                        File(into, name).outputStream().use { o -> i.copyTo(o) }
                    }
                }
            }
        }
    }

    private fun displayName(uri: Uri): String? =
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
            ?.takeIf { it.isNotBlank() }

    private fun safe(name: String): String = name.replace('/', '_').takeIf { it != "." && it != ".." } ?: "_"

    /** `primary:Music/X` → `/storage/emulated/0/Music/X`; other volumes are not reachable without vfs. */
    private fun pathOf(docId: String): String? {
        val volume = docId.substringBefore(':')
        val rel = docId.substringAfter(':', "")
        if (volume != "primary") return null
        return if (rel.isEmpty()) DlStorage.PRIMARY else "${DlStorage.PRIMARY}/$rel"
    }
}
