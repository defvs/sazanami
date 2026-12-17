package io.github.defvs.sazanami.storage

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.io.File

/** One folder the user granted, by its tree URI and the device path the node knows it by. */
data class FolderGrant(val uri: Uri, val path: String, val state: State) {
    enum class State {
        /** Installed: the node reads and writes it. */
        Ok,

        /** The grant is kept but the folder cannot be reached (deleted or renamed by another app, SD card out). */
        Lost,
    }

    /** Whether this folder is `p` or holds it. */
    fun covers(p: String): Boolean = p == path || p.startsWith("$path/")
}

/** Why a picked folder is refused; [message] says it to the user. */
sealed class GrantRefused(message: String) : Exception(message) {
    /** Another app's folder: a cloud drive, a network share. */
    class OtherProvider : GrantRefused(
        "Folders from other apps, such as cloud drives, cannot be used. Pick a folder on this device, its SD card " +
            "or a USB drive.",
    )

    /** The top of a volume. */
    class VolumeRoot : GrantRefused("Pick a folder inside the storage, such as Music, not the whole storage.")

    /** A volume the device does not have mounted now. */
    class NoVolume : GrantRefused("This storage is not available now. Is the SD card or USB drive in?")

    /** The system did not keep the grant (more than 512 folders, or the picker did not give one). */
    class NotKept(why: String) : GrantRefused("Sazanami could not keep access to this folder: $why")

    /** The node cannot use the folder. */
    class Unusable(why: String) : GrantRefused("This folder cannot be used: $why")
}

/**
 * The folders the user granted (SPEC §10, User folders): the system's list of persisted URI permissions is the list;
 * nothing else keeps it. Each granted folder is installed into the node's file access (`szn_sys::vfs`) under its
 * device path, so that the library folders, the download folder and group folders below them work as on the desktop,
 * by path.
 *
 * [installAll] runs at start, before the node starts, and at each return to the foreground. [accept] takes a folder
 * the picker returned ([Pickers.folder]); [release] gives one back. [lost] says which of the node's folders no grant
 * covers, for the UI to ask again (pick with [Pickers.folder] and the folder's [initialUri]).
 */
class FolderGrants(
    private val context: Context,
    /** The node's data folder: swap journals are kept in its `tmp/swaps`. */
    dataDir: String,
) {
    private val resolver: ContentResolver = context.contentResolver
    private val journals = File(dataDir, "tmp/swaps").path
    private val mutable = MutableStateFlow<List<FolderGrant>>(emptyList())

    /** The granted folders and their states. */
    val grants: StateFlow<List<FolderGrant>> = mutable.asStateFlow()

    /** Problems from the last [installAll] (a swap that could not be finished), to show once. */
    var problems: List<String> = emptyList()
        private set

    /**
     * Installs every granted folder; a grant whose folder cannot be reached is kept as [FolderGrant.State.Lost]. At
     * start, before the node starts, and again when the app comes back to the foreground (an SD card put back).
     */
    @Synchronized
    fun installAll(): List<FolderGrant> {
        val before = mutable.value.filter { it.state == FolderGrant.State.Ok }.map { it.path }.toSet()
        val volumes = StoragePaths.volumes(context)
        val out = ArrayList<FolderGrant>()
        val troubles = ArrayList<String>()
        for (p in resolver.persistedUriPermissions) {
            val uri = p.uri
            if (uri.authority != StoragePaths.AUTHORITY || !isTree(uri)) continue
            if (!p.isReadPermission || !p.isWritePermission) continue
            val top = DocumentsContract.getTreeDocumentId(uri)
            val path = StoragePaths.pathOf(top, volumes)
            if (path == null) {
                // A volume not mounted now: lost until it is back. Named by its ID; no path to show.
                out += FolderGrant(uri, top, FolderGrant.State.Lost)
                continue
            }
            val why = SafBridge.nativeMount(path, uri.toString(), top, journals)
            if (why != null) {
                Log.w(TAG, "$path: $why")
                if (why.startsWith(RECOVERY)) troubles += why.removePrefix(RECOVERY) else {
                    out += FolderGrant(uri, path, FolderGrant.State.Lost)
                    continue
                }
            }
            out += FolderGrant(uri, path, FolderGrant.State.Ok)
        }
        problems = troubles
        // A folder installed before and not now (its SD card taken out): uninstalled, so that it reads as missing.
        val now = out.filter { it.state == FolderGrant.State.Ok }.map { it.path }.toSet()
        for (p in before - now) SafBridge.nativeUnmount(p)
        mutable.value = out.sortedBy { it.path }
        return mutable.value
    }

    /**
     * Takes the folder the picker returned: refused for another app's folder or a whole volume; else the grant is
     * kept and the folder installed. Returns the grant, whose [FolderGrant.path] goes to the node's API.
     */
    @Synchronized
    fun accept(uri: Uri): Result<FolderGrant> {
        if (uri.authority != StoragePaths.AUTHORITY) return Result.failure(GrantRefused.OtherProvider())
        val top = DocumentsContract.getTreeDocumentId(uri)
        if (StoragePaths.isVolumeRoot(top)) return Result.failure(GrantRefused.VolumeRoot())
        val path = StoragePaths.pathOf(top, StoragePaths.volumes(context))
            ?: return Result.failure(GrantRefused.NoVolume())
        try {
            resolver.takePersistableUriPermission(uri, RW)
        } catch (e: SecurityException) {
            return Result.failure(GrantRefused.NotKept(e.message ?: "no grant"))
        }
        val why = SafBridge.nativeMount(path, uri.toString(), top, journals)
        if (why != null && !why.startsWith(RECOVERY)) {
            releaseUri(uri)
            return Result.failure(GrantRefused.Unusable(why))
        }
        val g = FolderGrant(uri, path, FolderGrant.State.Ok)
        mutable.value = (mutable.value.filter { it.uri != uri } + g).sortedBy { it.path }
        return Result.success(g)
    }

    /** Gives a folder's grant back (the folder is no longer one of the node's) and uninstalls it. */
    @Synchronized
    fun release(path: String) {
        for (g in mutable.value.filter { it.path == path }) {
            SafBridge.nativeUnmount(g.path)
            releaseUri(g.uri)
        }
        mutable.value = mutable.value.filter { it.path != path }
    }

    /** The grant that covers a device path (the deepest), or null. */
    fun covering(path: String): FolderGrant? =
        mutable.value.filter { it.state == FolderGrant.State.Ok && it.covers(path) }.maxByOrNull { it.path.length }

    /** The node's folders (library folders, the download folder) that no working grant covers: to ask again. */
    fun lost(nodeFolders: Collection<String>): List<String> = nodeFolders.filter { covering(it) == null }

    /**
     * Where the picker opens for a folder: the folder itself when the device has it, else the nearest existing
     * folder above (`Music` for `Music/Sazanami` not made yet); null when outside every volume.
     */
    fun initialUri(path: String): Uri? {
        val id = StoragePaths.docIdOf(path, StoragePaths.volumes(context)) ?: return null
        return DocumentsContract.buildDocumentUri(StoragePaths.AUTHORITY, id)
    }

    private fun releaseUri(uri: Uri) {
        try {
            resolver.releasePersistableUriPermission(uri, RW)
        } catch (_: SecurityException) {
        }
    }

    private fun isTree(uri: Uri): Boolean = uri.pathSegments.firstOrNull() == "tree"

    companion object {
        private const val TAG = "szn.storage"
        private const val RW = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION

        /** How `nativeMount` marks a folder that is installed but had a swap it could not finish. */
        const val RECOVERY = "recovery: "
    }
}
