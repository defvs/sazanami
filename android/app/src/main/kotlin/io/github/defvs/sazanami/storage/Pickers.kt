package io.github.defvs.sazanami.storage

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.activity.result.contract.ActivityResultContracts
import java.io.FileNotFoundException

/**
 * The system pickers the app uses (SAF only; never all-files access), as activity result contracts for
 * `rememberLauncherForActivityResult`:
 * - [folder]: a folder to grant (library folder, download folder, rebuild-to folder); hand the result to
 *   [FolderGrants.accept]. Input: where to open ([FolderGrants.initialUri]) or null.
 * - [zip]: a ZIP to import; hand it to [Picked.zip] for the path the node's API takes.
 * - [keyFile]: a root key file to read; open it with [Picked.open] ("r") for the node.
 * - [saveKeyFile]: where to save a new root key file, opening in Documents/ (not Download/, which other apps read);
 *   open it with [Picked.open] ("w").
 */
object Pickers {
    /** A folder, with a read and write grant the app can keep. */
    val folder = object : ActivityResultContracts.OpenDocumentTree() {
        override fun createIntent(context: Context, input: Uri?): Intent = super.createIntent(context, input).addFlags(
            Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION,
        )
    }

    /** The MIME types a ZIP is given by the device's providers. */
    val ZIP_TYPES = arrayOf("application/zip", "application/x-zip-compressed", "application/x-zip")

    /** A ZIP to import (launch with [ZIP_TYPES]). */
    val zip = ActivityResultContracts.OpenDocument()

    /** A root key file to read (launch with any MIME type: key files have none of their own). */
    val keyFile = object : ActivityResultContracts.OpenDocument() {
        override fun createIntent(context: Context, input: Array<String>): Intent =
            super.createIntent(context, input).putExtra(DocumentsContract.EXTRA_INITIAL_URI, documents())
    }

    /** Where to save a new root key file (launch with the file name). */
    val saveKeyFile = object : ActivityResultContracts.CreateDocument("application/octet-stream") {
        override fun createIntent(context: Context, input: String): Intent =
            super.createIntent(context, input).putExtra(DocumentsContract.EXTRA_INITIAL_URI, documents())
    }

    /** Shared storage's Documents folder, where key files are offered to go. */
    fun documents(): Uri =
        DocumentsContract.buildDocumentUri(StoragePaths.AUTHORITY, "${StoragePaths.PRIMARY}:Documents")
}

/** Documents the user picked alone. */
object Picked {
    /** Opens a picked document ("r", or "w" for a new key file); the node takes and closes the descriptor. */
    fun open(context: Context, uri: Uri, mode: String): ParcelFileDescriptor =
        context.contentResolver.openFileDescriptor(uri, mode) ?: throw FileNotFoundException(uri.toString())

    /**
     * Installs a picked ZIP for the node, read only, for as long as the app runs; returns the path to give the
     * import API (`POST /api/import`). Its name is the document's own, so the import takes the release's name from it.
     */
    fun zip(context: Context, uri: Uri): String = file(context, uri, "picked.zip")

    /**
     * Installs any picked document for the node the same way (read only, while the app runs) and returns its path:
     * for the API fields that take a file to read, such as a profile picture (`avatar`). [fallback] names it when the
     * provider gives no name.
     */
    fun file(context: Context, uri: Uri, fallback: String = "picked"): String {
        val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
            ?.takeIf { it.isNotBlank() && !it.contains('/') }
            ?: fallback
        return SafBridge.nativeMountPicked(uri.toString(), name)
    }
}
