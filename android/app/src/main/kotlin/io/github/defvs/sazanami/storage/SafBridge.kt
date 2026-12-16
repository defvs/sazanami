package io.github.defvs.sazanami.storage

import android.content.ContentProviderClient
import android.content.ContentResolver
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.os.RemoteException
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import androidx.annotation.Keep
import androidx.core.net.toUri
import java.io.FileNotFoundException

/**
 * The calls the node makes to reach the user's folders (crates/szn-sys `vfs::saf`): the device's storage provider's
 * documents, listed, opened, created, renamed, moved and deleted, as plain values and file descriptors. The native
 * library calls these from its own threads; nothing here keeps state but the resolver.
 *
 * `tree` is the tree URI of the folder grant a document is reached through, and `doc` its document ID; for a document
 * the user picked alone (a ZIP to import), `tree` is empty and `doc` is the document's URI.
 *
 * Failures are thrown and become the node's errors by class: [FileNotFoundException] (no such document),
 * [IllegalStateException] "Already exists" (a move onto a taken name), [SecurityException] (no grant),
 * [UnsupportedOperationException], anything else. A document that does not exist is a [FileNotFoundException] from
 * every call ([found]).
 */
@Keep
object SafBridge {
    @Volatile private var resolver: ContentResolver? = null
    private var client: ContentProviderClient? = null
    private val lock = Any()

    /** Lets the native library call this object; once per process, after the library is loaded. */
    @Synchronized
    fun install(context: Context) {
        if (resolver != null) return
        resolver = context.applicationContext.contentResolver
        nativeInit()
    }

    private fun cr(): ContentResolver = resolver ?: throw IllegalStateException("storage is not set up")

    /**
     * Runs a call on a document, a missing one failing with [FileNotFoundException]. Through a tree URI the storage
     * provider first checks that the document is below the tree's top, and for one that does not exist that check
     * fails with an [IllegalArgumentException] ("Failed to determine if ... is child of ...:
     * java.io.FileNotFoundException: Missing file for ..."): only its message crosses from the provider's process.
     */
    private inline fun <T> found(doc: String, f: () -> T): T = try {
        f()
    } catch (e: IllegalArgumentException) {
        val m = e.message ?: throw e
        if ("FileNotFoundException" in m || "Missing file" in m) throw FileNotFoundException("no document $doc") else throw e
    }

    private fun uri(tree: String, doc: String): Uri =
        if (tree.isEmpty()) doc.toUri() else DocumentsContract.buildDocumentUriUsingTree(tree.toUri(), doc)

    /** A query through one client kept for the device's storage provider (one per call costs a binder trip). */
    private fun <T> query(u: Uri, projection: Array<String>, f: (Cursor?) -> T): T {
        if (u.authority != StoragePaths.AUTHORITY) return cr().query(u, projection, null, null, null).use(f)
        repeat(2) { attempt ->
            val c = synchronized(lock) {
                client ?: cr().acquireUnstableContentProviderClient(StoragePaths.AUTHORITY)?.also { client = it }
            } ?: throw FileNotFoundException("the device's storage is not available")
            try {
                return c.query(u, projection, null, null, null).use(f)
            } catch (e: RemoteException) {
                // The provider's process died: a new client, once.
                synchronized(lock) {
                    if (client === c) {
                        client = null
                        c.close()
                    }
                }
                if (attempt == 1) throw e
            }
        }
        error("unreachable")
    }

    private val COLUMNS = arrayOf(
        Document.COLUMN_DOCUMENT_ID,
        Document.COLUMN_DISPLAY_NAME,
        Document.COLUMN_MIME_TYPE,
        Document.COLUMN_SIZE,
        Document.COLUMN_LAST_MODIFIED,
    )

    /** One document as five values: ID, name, `d` or `f`, size and modification time (ms) in decimal, or null. */
    private fun row(c: Cursor, out: MutableList<String?>) {
        out += c.getString(0)
        out += c.getString(1)
        out += if (c.getString(2) == Document.MIME_TYPE_DIR) "d" else "f"
        out += if (c.isNull(3)) null else c.getLong(3).toString()
        out += if (c.isNull(4)) null else c.getLong(4).toString()
    }

    /** The documents in a folder, five values each (see [row]): one query. */
    @JvmStatic
    @Keep
    fun children(tree: String, doc: String): Array<String?> = found(doc) {
        val u = DocumentsContract.buildChildDocumentsUriUsingTree(tree.toUri(), doc)
        query(u, COLUMNS) { c ->
            c ?: throw FileNotFoundException("no folder $doc")
            val out = ArrayList<String?>(c.count * 5)
            while (c.moveToNext()) row(c, out)
            out.toTypedArray()
        }
    }

    /** One document's five values (see [row]). */
    @JvmStatic
    @Keep
    fun stat(tree: String, doc: String): Array<String?> = found(doc) {
        query(uri(tree, doc), COLUMNS) { c ->
            if (c == null || !c.moveToFirst()) throw FileNotFoundException("no document $doc")
            val out = ArrayList<String?>(5)
            row(c, out)
            // A document picked alone may not give its own ID: its URI is its name here.
            if (tree.isEmpty()) out[0] = doc
            out.toTypedArray()
        }
    }

    /** Opens a document ("r", "rw" or "rwt"); the descriptor is the caller's to close. */
    @JvmStatic
    @Keep
    fun open(tree: String, doc: String, mode: String): Int = found(doc) {
        val pfd = cr().openFileDescriptor(uri(tree, doc), mode) ?: throw FileNotFoundException("cannot open $doc")
        pfd.detachFd()
    }

    /** Creates a folder or an empty file in `parent`; returns the ID of what was made (the provider may rename it). */
    @JvmStatic
    @Keep
    fun create(tree: String, parent: String, dir: Boolean, name: String): String = found(parent) {
        // application/octet-stream: the provider keeps the name as given, adding no extension.
        val mime = if (dir) Document.MIME_TYPE_DIR else "application/octet-stream"
        val made = DocumentsContract.createDocument(cr(), uri(tree, parent), mime, name)
            ?: throw FileNotFoundException("cannot create $name in $parent")
        DocumentsContract.getDocumentId(made)
    }

    /** Renames a document; returns its new ID (the provider may change the name). */
    @JvmStatic
    @Keep
    fun rename(tree: String, doc: String, name: String): String = found(doc) {
        val renamed = DocumentsContract.renameDocument(cr(), uri(tree, doc), name)
        if (renamed == null) doc else DocumentsContract.getDocumentId(renamed)
    }

    /** Moves a document from one folder to another; returns its new ID. Fails when the name is taken there. */
    @JvmStatic
    @Keep
    fun move(tree: String, doc: String, from: String, to: String): String = found(doc) {
        val moved = DocumentsContract.moveDocument(cr(), uri(tree, doc), uri(tree, from), uri(tree, to))
            ?: throw FileNotFoundException("cannot move $doc")
        DocumentsContract.getDocumentId(moved)
    }

    /** Deletes a document, a folder with all it holds. */
    @JvmStatic
    @Keep
    fun delete(tree: String, doc: String): Unit = found(doc) {
        if (!DocumentsContract.deleteDocument(cr(), uri(tree, doc))) throw FileNotFoundException("cannot delete $doc")
    }

    // The native library (crates/szn-mobile, storage.rs).

    /** Keeps this class for the native library's threads (they cannot look up the app's classes). */
    @JvmStatic private external fun nativeInit()

    /**
     * Installs a granted folder: `path` (its device path) is reached through the tree `tree` from its top document
     * `top`. Swaps cut short in it are finished first, with the journals in the data folder's `journals`. Returns
     * null, or why it cannot be used.
     */
    @JvmStatic external fun nativeMount(path: String, tree: String, top: String, journals: String): String?

    /** Removes an installed folder. */
    @JvmStatic external fun nativeUnmount(path: String)

    /** Installs a document picked alone, read only; returns the path the node reads it at, or throws. */
    @Throws(java.io.IOException::class)
    @JvmStatic external fun nativeMountPicked(uri: String, name: String): String
}
