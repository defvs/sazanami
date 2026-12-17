package io.github.defvs.sazanami.storage

import android.content.Context
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import java.io.File

/**
 * Paths of the device's storage, and how the folders the user picks map to them (SPEC §10, User folders).
 *
 * The device's own storage provider (ExternalStorageProvider) names a document `<root>:<path below it>`: `primary`
 * for the phone's shared storage, a volume's UUID (`1A2B-3C4D`) for an SD card or a USB drive, `home` for the
 * Documents folder of shared storage. The node keeps real device paths, so a picked folder is named by the path the
 * document ID gives: `primary:Music` is `/storage/emulated/0/Music` (the user's own number), `1A2B-3C4D:Music` is
 * `/storage/1A2B-3C4D/Music`.
 */
object StoragePaths {
    /** The device's own storage provider: the only one whose folders the node uses. */
    const val AUTHORITY = "com.android.externalstorage.documents"

    /** The root ID of the phone's shared storage. */
    const val PRIMARY = "primary"

    /** The root ID of shared storage's Documents folder. */
    const val HOME = "home"

    /** That folder's name (`Environment.DIRECTORY_DOCUMENTS`, which is not a constant to the compiler). */
    private const val DOCUMENTS = "Documents"

    /** `<root>:<path>` split in two, or null when it has no `:`. */
    fun split(docId: String): Pair<String, String>? {
        val i = docId.indexOf(':')
        if (i <= 0) return null
        return docId.substring(0, i) to docId.substring(i + 1).trim('/')
    }

    /**
     * The device path of a document of the device's storage provider, given each volume's directory by root ID
     * ([volumes]); null for a root the device does not have (an SD card taken out).
     */
    fun pathOf(docId: String, volumes: Map<String, String>): String? {
        val (root, rel) = split(docId) ?: return null
        val base = when (root) {
            HOME -> volumes[PRIMARY]?.let { "$it/$DOCUMENTS" }
            else -> volumes[root]
        } ?: return null
        return if (rel.isEmpty()) base else "$base/$rel"
    }

    /** The document ID of a device path, the reverse of [pathOf] (never a `home:` ID); null outside every volume. */
    fun docIdOf(path: String, volumes: Map<String, String>): String? {
        val p = path.trimEnd('/')
        // The deepest volume first: none is inside another today, but the rule costs nothing.
        for ((root, dir) in volumes.entries.sortedByDescending { it.value.length }) {
            if (p == dir) return "$root:"
            if (p.startsWith("$dir/")) return "$root:${p.substring(dir.length + 1)}"
        }
        return null
    }

    /** Whether a document ID names the top of a volume (`primary:`, `1A2B-3C4D:`); `home:` is a folder in one. */
    fun isVolumeRoot(docId: String): Boolean {
        val (root, rel) = split(docId) ?: return false
        return root != HOME && rel.isEmpty()
    }

    /** Each mounted volume's directory by its root ID (`primary`, then the UUID of each SD card or USB drive). */
    fun volumes(context: Context): Map<String, String> {
        val out = LinkedHashMap<String, String>()
        @Suppress("DEPRECATION")
        out[PRIMARY] = Environment.getExternalStorageDirectory().absolutePath
        val sm = context.getSystemService(StorageManager::class.java) ?: return out
        for (v in sm.storageVolumes) {
            if (v.isPrimary) continue
            val uuid = v.uuid ?: continue
            if (v.state != Environment.MEDIA_MOUNTED && v.state != Environment.MEDIA_MOUNTED_READ_ONLY) continue
            val dir = if (Build.VERSION.SDK_INT >= 30) v.directory?.absolutePath else null
            out[uuid] = dir ?: File("/storage", uuid).absolutePath
        }
        return out
    }
}
