package io.github.defvs.sazanami.backup

import android.content.Context
import android.content.SharedPreferences
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.NodeController
import io.github.defvs.sazanami.ffi.BackupContents
import io.github.defvs.sazanami.ffi.BackupFile
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.library.LibFilters
import io.github.defvs.sazanami.library.LibPrefs
import io.github.defvs.sazanami.setup.displayName
import io.github.defvs.sazanami.setup.openDocument
import io.github.defvs.sazanami.theme.ThemeChoice
import io.github.defvs.sazanami.theme.ThemeMode
import io.github.defvs.sazanami.theme.ThemePrefs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import java.io.File
import kotlin.time.Duration.Companion.minutes

/**
 * Backups on the phone (docs/android/platform.md, Backups): the copy of the backup file the node keeps for Android's
 * own backup, the one that backup brought back to a new install, the app's preferences kept in backups, and the
 * last restore's report while the app runs.
 *
 * Made once by [io.github.defvs.sazanami.core.AppServices], before the node first starts.
 */
class Backups(context: Context, private val node: NodeController, private val theme: ThemePrefs) {
    private val app = context.applicationContext

    /**
     * The copy for Android's backup, in the app's files (`filesDir`, which Android's backup takes; the backup rules
     * take this file only). The node rewrites it after a change that matters and daily.
     */
    val systemFile = File(app.filesDir, SYSTEM_FILE)

    /**
     * The copy Android's backup brought back, taken before the node first starts: in `noBackupFilesDir`, offered at the
     * first start, deleted once the restore step is done.
     */
    private val broughtBackFile = File(app.noBackupFilesDir, BROUGHT_BACK_FILE)
    private val brought = MutableStateFlow(false)

    /** Whether a file Android's backup brought back waits for the first start's restore step. */
    val broughtBack: StateFlow<Boolean> = brought.asStateFlow()

    /** Its path, while there is one. */
    val broughtBackPath: String? get() = broughtBackFile.takeIf { it.isFile }?.path

    private val report = MutableStateFlow<RestoreReport?>(null)

    /** The last restore's report, while the app runs: its folders to pick again stay on the Backup page. */
    val lastRestore: StateFlow<RestoreReport?> = report.asStateFlow()

    private val restoringNow = MutableStateFlow(false)

    /**
     * Set while a restore runs, whichever page started it: a page made again (a rotation) still sees it, and it ends
     * with the node's call even when that page is gone.
     */
    val restoring: StateFlow<Boolean> = restoringNow.asStateFlow()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val library: SharedPreferences = app.getSharedPreferences(LIBRARY_PREFS, Context.MODE_PRIVATE)
    private val libraryChanged = MutableStateFlow(0)

    // Kept here: SharedPreferences hold their listeners weakly.
    private val libraryListener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> libraryChanged.value++ }
    private var sent: JsonObject? = null

    init {
        takeBroughtBack()
        systemFile.parentFile?.mkdirs()
        // While the restore step waits, the node writes no copy: the one that came back stays for Android's backup.
        node.setSystemBackup(if (brought.value) null else systemFile.path)
        library.registerOnSharedPreferenceChangeListener(libraryListener)
        scope.launch {
            combine(node.state, theme.choice, libraryChanged) { s, _, _ -> s }.collect { s ->
                if (s is NodeState.Running) sendPrefs()
            }
        }
    }

    /**
     * On a phone with no node yet, the backup file in the app's files was brought back by Android's backup (a new
     * install, a new phone): a copy goes aside for the restore step, and the file stays, for Android's backup to
     * keep until the node writes its own.
     */
    private fun takeBroughtBack() {
        if (node.state.value is NodeState.NoNode) {
            if (systemFile.isFile) {
                broughtBackFile.parentFile?.mkdirs()
                runCatching { systemFile.copyTo(broughtBackFile, overwrite = true) }
                    .onSuccess { Log.i(TAG, "a backup file came back with Android's backup") }
                    .onFailure { Log.w(TAG, "cannot take the file Android's backup brought back", it) }
            }
        } else if (broughtBackFile.isFile) {
            // The node was set up and the app stopped before the restore step was done: the step does not come back.
            broughtBackFile.delete()
            broughtBackFile.parentFile?.delete()
        }
        brought.value = broughtBackFile.isFile
    }

    /**
     * The restore step is done (restored, skipped, or the file is another identity's): the file goes, and the node
     * keeps the copy for Android's backup from its next start.
     */
    fun dropBroughtBack() {
        broughtBackFile.delete()
        broughtBackFile.parentFile?.delete()
        brought.value = false
        node.setSystemBackup(systemFile.path)
    }

    /**
     * The first start's steps after its restore (null: no restore, every step), in memory: the setup's steps read it
     * to go on.
     */
    var setupSteps: SetupSteps? = null

    /** A restore was made: keeps its report, applies its preferences when [prefs]. */
    fun restored(r: RestoreReport, prefs: Boolean) {
        report.value = r
        if (prefs) applyPrefs(r.prefs["android"] as? JsonObject)
    }

    /** The report's folders to pick again, less [path] (picked again). */
    fun picked(path: String) {
        val r = report.value ?: return
        report.value = r.copy(folders = r.folders.map { if (it.path == path) it.copy(state = "added") else it })
    }

    /** The report's settings folders to pick again, less [key]'s (and [also], set with it). */
    fun settingPicked(key: String, also: List<String>) {
        report.value = report.value?.settingPicked(key, also)
    }

    // ---- a restore under way (the root key and the file stay in the node's library; see NodeController) ----

    /** The backup file taken in for a restore: its name as the picker gave it (empty: Android's backup's). */
    data class Picked(val name: String, val file: BackupFile, val android: Boolean)

    /** The file taken in, while a restore is under way. */
    var picked by mutableStateOf<Picked?>(null)
        private set

    /** What it holds, once opened. */
    var contents by mutableStateOf<BackupContents?>(null)
        private set

    /** Whether the root key is in hand (the first start's, or the one that opened the file). */
    var holdsRoot by mutableStateOf(node.backupHoldsRoot())
        private set

    /** Reads again whether the root key is in hand (the setup's identity calls hold it); returns it. */
    fun held(): Boolean {
        holdsRoot = node.backupHoldsRoot()
        return holdsRoot
    }

    /**
     * Waits until the node runs, for a minute at most: it stops while a picker covers the app (NodeKeeper) and starts
     * again when the app comes back, as the picker's answer arrives.
     */
    suspend fun running(): Boolean = withTimeoutOrNull(1.minutes) { node.state.first { it is NodeState.Running } } != null

    /** Takes in a backup file the user picked. */
    suspend fun load(context: Context, uri: Uri): Result<BackupFile> {
        contents = null
        running()
        val r = runCatching { openDocument(context, uri, "r") }.fold({ node.backupLoad(it) }, { Result.failure(it) })
        picked = r.getOrNull()?.let { Picked(displayName(context, uri), it, android = false) }
        held()
        return r
    }

    /** Takes in the file Android's backup brought back; one that cannot be (another identity's, damaged) is dropped. */
    suspend fun loadBroughtBack(): Result<BackupFile> {
        val path = broughtBackPath ?: return Result.failure(IllegalStateException("no file"))
        contents = null
        val r = node.backupLoad(path)
        picked = r.getOrNull()?.let { Picked("", it, android = true) }
        if (r.isFailure) dropBroughtBack()
        held()
        return r
    }

    /** Opens the file with the root key in hand. */
    suspend fun openHeld(): Result<BackupContents> = running().let { opened(node.backupOpenHeld()) }

    /** Opens the file with the recovery words. */
    suspend fun openWords(words: String): Result<BackupContents> = running().let { opened(node.backupOpenWords(words)) }

    /** Opens the file with a root key file ([file] opened "r"). */
    suspend fun openKeyFile(file: ParcelFileDescriptor, passphrase: String?): Result<BackupContents> =
        running().let { opened(node.backupOpenKeyFile(file, passphrase)) }

    private fun opened(r: Result<BackupContents>): Result<BackupContents> {
        contents = r.getOrNull()
        held()
        return r
    }

    /**
     * Restores the opened file; [prefs]: the app's preferences too. The key and the file are wiped once done. It runs
     * here, not in the page's scope: a page that goes while it runs (a rotation) does not stop its end (the report, the
     * preferences), and the page made again shows the report. Its end is on the main thread, as the page's was.
     */
    suspend fun restore(settings: Boolean, folders: Boolean, revokeOld: Boolean, prefs: Boolean): Result<RestoreReport> {
        restoringNow.value = true
        return scope.async(Dispatchers.Main.immediate) {
            try {
                running()
                val r = node.backupRestore(settings, folders, revokeOld).mapCatching { RestoreReport.parse(it) }
                r.onSuccess {
                    restored(it, prefs)
                    picked = null
                    contents = null
                    // The first start's restore step is done: the node writes its own copy for Android's backup again.
                    if (brought.value) dropBroughtBack()
                }
                held()
                r
            } finally {
                restoringNow.value = false
            }
        }.await()
    }

    /** Drops the restore under way: the root key and the file are wiped. */
    fun forget() {
        node.backupForget()
        picked = null
        contents = null
        held()
    }

    /** The app's preferences kept in backups (the look, and what the Library shows and from where). */
    fun prefs(): JsonObject = PrefsCodec.encode(theme.choice.value, LibPrefs(app).filters())

    /** Puts back the preferences a backup gave (`prefs.android`); what is missing or unknown stays as it is. */
    fun applyPrefs(p: JsonObject?) {
        val d = PrefsCodec.decode(p ?: return)
        d.mode?.let { theme.setMode(it) }
        d.dynamic?.let { theme.setDynamic(it) }
        if (d.hidden != null || d.sourcesOff != null) {
            val now = LibPrefs(app).filters()
            LibPrefs(app).save(LibFilters(hidden = d.hidden ?: now.hidden, sourcesOff = d.sourcesOff ?: now.sourcesOff))
        }
    }

    /** Sends the preferences to the node when they differ from those it was last given. */
    private suspend fun sendPrefs() {
        val p = prefs()
        if (p == sent) return
        when (val r = node.api.post<JsonObject, PrefsBody>("/api/backup/prefs", PrefsBody(PLATFORM, p))) {
            is ApiResult.Ok -> sent = p
            is ApiResult.Failure -> Log.w(TAG, "prefs: ${r.message}")
        }
    }

    companion object {
        private const val TAG = "szn.backup"
        const val PLATFORM = "android"

        /** The copy for Android's backup, in `filesDir` (the backup rules name this path). */
        const val SYSTEM_FILE = "backup/sazanami.szbackup"
        private const val BROUGHT_BACK_FILE = "brought-back/sazanami.szbackup"
        private const val LIBRARY_PREFS = "library"
    }
}

/**
 * The app's preferences as a backup keeps them (`prefs.android`): `theme` (`system`, `light`, `dark`), `dynamic`,
 * and `library` `{hidden, sources_off}` (the Library's kept filters).
 */
object PrefsCodec {
    /** What a backup's preferences set; null: not set there, or unknown. */
    data class Decoded(
        val mode: ThemeMode? = null,
        val dynamic: Boolean? = null,
        val hidden: Set<String>? = null,
        val sourcesOff: Set<String>? = null,
    )

    fun encode(t: ThemeChoice, f: LibFilters): JsonObject = JsonObject(
        mapOf(
            "theme" to JsonPrimitive(t.mode.name.lowercase()),
            "dynamic" to JsonPrimitive(t.dynamic),
            "library" to JsonObject(
                mapOf(
                    "hidden" to JsonArray(f.hidden.sorted().map(::JsonPrimitive)),
                    "sources_off" to JsonArray(f.sourcesOff.sorted().map(::JsonPrimitive)),
                ),
            ),
        ),
    )

    fun decode(p: JsonObject): Decoded {
        val mode = (p["theme"] as? JsonPrimitive)?.contentOrNull
        val lib = p["library"] as? JsonObject
        fun set(key: String): Set<String>? =
            (lib?.get(key) as? JsonArray)?.mapNotNull { (it as? JsonPrimitive)?.takeIf { v -> v.isString }?.content }?.toSet()
        return Decoded(
            mode = ThemeMode.entries.firstOrNull { it.name.equals(mode, ignoreCase = true) },
            dynamic = (p["dynamic"] as? JsonPrimitive)?.booleanOrNull,
            hidden = set("hidden"),
            sourcesOff = set("sources_off"),
        )
    }
}
