package io.github.defvs.sazanami.api

import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import io.github.defvs.sazanami.ffi.BackupContents
import io.github.defvs.sazanami.ffi.BackupFile
import io.github.defvs.sazanami.ffi.Identity
import io.github.defvs.sazanami.ffi.NewIdentity
import io.github.defvs.sazanami.ffi.NodeListener
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.ffi.SznException
import io.github.defvs.sazanami.ffi.SznNode
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.time.Duration
import kotlin.time.Duration.Companion.minutes
import kotlin.time.Duration.Companion.seconds

/**
 * The node in the app's process (crates/szn-mobile): its [state] as a flow, start and stop, and its setup with an
 * identity. One instance for the app (`AppServices.node`), made by the Application, which starts the node while the
 * app is open; a foreground service (platform) may keep it running after.
 *
 * Identity calls return [Result]s whose failures are [SznException]s: `AlreadySetUp`, `PassphraseNeeded`,
 * `WrongPassphrase`, `BadKeyFile`, `BadWords`, `Failed`, each with a message to show; the backup calls also
 * `BadBackup`.
 */
class NodeController(
    private val node: SznNode,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val mutableState = MutableStateFlow(node.state())

    /**
     * The node's state, updated from the native library's thread, and at once by the calls below: when one returns,
     * [state] already shows what it did (a node just set up is `Stopped`, one just started is `Starting`).
     */
    val state: StateFlow<NodeState> = mutableState.asStateFlow()

    /** The API of this node. */
    val api: SznApi = SznApi(NodeTransport(node), io = io)

    /** The node's data folder. */
    val dataDir: String get() = node.dataDir()

    init {
        node.setListener(object : NodeListener {
            override fun onState(state: NodeState) {
                Log.i(TAG, "node: ${state.describe()}")
                mutableState.value = state
            }
        })
    }

    /** Starts the node unless it runs, is starting, or is not set up; returns at once. */
    fun start() {
        if (node.state() is NodeState.NoNode) return
        try {
            node.start()
        } catch (e: SznException) {
            Log.w(TAG, "start: ${e.message}")
        }
        refresh()
    }

    /** Stops the node, waiting up to [timeout]; returns the state then. */
    suspend fun stop(timeout: Duration = STOP_TIMEOUT): NodeState =
        withContext(io) { node.stop(timeout.inWholeMilliseconds.toULong()).also { refresh() } }

    /** Stops and starts the node again. */
    suspend fun restart(timeout: Duration = STOP_TIMEOUT): Result<NodeState> = withContext(io) {
        catching { node.restart(timeout.inWholeMilliseconds.toULong()) }
    }

    /** Waits up to [timeout] for the node to leave `Starting`; returns the state then. */
    suspend fun awaitStarted(timeout: Duration = 60.seconds): NodeState =
        withTimeoutOrNull(timeout) {
            // The node's own state decides: the flow can briefly show an older one (see [refresh]).
            state.first { it !is NodeState.Starting && node.state() !is NodeState.Starting }
            node.state()
        } ?: node.state()

    /**
     * Sets the node up with a new identity. [rootKeyFile]: the document the user picked to save the root key file
     * in, opened for writing ("w"); it is closed here. Returns the recovery words, to show once.
     */
    suspend fun createIdentity(
        rootKeyFile: ParcelFileDescriptor,
        passphrase: String? = null,
        label: String? = deviceLabel(),
    ): Result<NewIdentity> = withContext(io) {
        catching { node.createIdentity(rootKeyFile.detachFd(), passphrase.orNullIfEmpty(), label) }
    }

    /** Sets the node up from 24 recovery words; with [rootKeyFile] (opened "w"), the root key file is saved there too. */
    suspend fun restoreFromWords(
        words: String,
        rootKeyFile: ParcelFileDescriptor? = null,
        passphrase: String? = null,
        label: String? = deviceLabel(),
    ): Result<Identity> = withContext(io) {
        catching { node.restoreFromWords(words, rootKeyFile?.detachFd(), passphrase.orNullIfEmpty(), label) }
    }

    /** Sets the node up from a root key file ([rootKeyFile] opened "r"; closed here). */
    suspend fun restoreFromKeyFile(
        rootKeyFile: ParcelFileDescriptor,
        passphrase: String? = null,
        label: String? = deviceLabel(),
    ): Result<Identity> = withContext(io) {
        catching { node.restoreFromKeyFile(rootKeyFile.detachFd(), passphrase.orNullIfEmpty(), label) }
    }

    // ---- ui-set: identities added to the running node, devices revoked (Settings, Identity) ----------------------
    // Each first waits for the node to run: they come right after a picker, which may have stopped it.

    /** Adds a new identity to the running node; its root key file goes to [rootKeyFile] (opened "w"). */
    suspend fun addNewIdentity(
        rootKeyFile: ParcelFileDescriptor,
        passphrase: String? = null,
        label: String? = deviceLabel(),
    ): Result<NewIdentity> = withContext(io) {
        running()
        catching { node.addNewIdentity(rootKeyFile.detachFd(), passphrase.orNullIfEmpty(), label) }
    }

    /** Adds an existing identity from its recovery words; with [rootKeyFile] (opened "w") its file is saved too. */
    suspend fun addIdentityFromWords(
        words: String,
        rootKeyFile: ParcelFileDescriptor? = null,
        passphrase: String? = null,
        label: String? = deviceLabel(),
    ): Result<Identity> = withContext(io) {
        running()
        catching { node.addIdentityFromWords(words, rootKeyFile?.detachFd(), passphrase.orNullIfEmpty(), label) }
    }

    /** Adds an existing identity from its root key file ([rootKeyFile] opened "r"). */
    suspend fun addIdentityFromKeyFile(
        rootKeyFile: ParcelFileDescriptor,
        passphrase: String? = null,
        label: String? = deviceLabel(),
    ): Result<Identity> = withContext(io) {
        running()
        catching { node.addIdentityFromKeyFile(rootKeyFile.detachFd(), passphrase.orNullIfEmpty(), label) }
    }

    /** Revokes [device] (`szd1…`) of [identity] (`szn1…`) with the identity's root key file (opened "r"). */
    suspend fun revokeDevice(
        identity: String,
        device: String,
        rootKeyFile: ParcelFileDescriptor,
        passphrase: String? = null,
    ): Result<Long> = withContext(io) {
        running()
        catching { node.revokeDevice(identity, device, rootKeyFile.detachFd(), passphrase.orNullIfEmpty()).toLong() }
    }

    /**
     * Waits until the node runs, for a minute at most (as the backup's calls): it stops while a picker covers the app
     * (NodeKeeper) and starts again when the app comes back, as the picker's answer arrives.
     */
    private suspend fun running() {
        withTimeoutOrNull(1.minutes) { state.first { it is NodeState.Running } }
    }

    // ---- backup: the copy for Android's backup, save, and a restore in steps (crates/szn-mobile backup.rs) ------

    /** The file the node keeps for Android's own backup, from its next start. */
    fun setSystemBackup(path: String?) = node.setSystemBackup(path)

    /** Writes the running node's backup to a document the user made ([file] opened "w"; closed here). Its size. */
    suspend fun backupSave(file: ParcelFileDescriptor, blobs: Boolean = true): Result<Long> = withContext(io) {
        catching { node.backupSave(file.detachFd(), blobs).toLong() }
    }

    /** A restore's first step: the backup file picked ([file] opened "r"; closed here), read into the library. */
    suspend fun backupLoad(file: ParcelFileDescriptor): Result<BackupFile> = withContext(io) {
        catching { node.backupLoad(file.detachFd()) }
    }

    /** As [backupLoad], for a file in the app's own folders. */
    suspend fun backupLoad(path: String): Result<BackupFile> = withContext(io) { catching { node.backupLoadPath(path) } }

    /** Whether the library holds a root key: the first start's, or the one that opened the file. */
    fun backupHoldsRoot(): Boolean = node.backupHoldsRoot()

    /** Opens the file loaded with the root key held. */
    suspend fun backupOpenHeld(): Result<BackupContents> = withContext(io) { catching { node.backupOpenHeld() } }

    /** Opens the file loaded with 24 recovery words. */
    suspend fun backupOpenWords(words: String): Result<BackupContents> = withContext(io) {
        catching { node.backupOpenWords(words) }
    }

    /** Opens the file loaded with a root key file ([rootKeyFile] opened "r"; closed here). */
    suspend fun backupOpenKeyFile(rootKeyFile: ParcelFileDescriptor, passphrase: String? = null): Result<BackupContents> =
        withContext(io) { catching { node.backupOpenKeyFile(rootKeyFile.detachFd(), passphrase.orNullIfEmpty()) } }

    /** Restores the opened backup into the running node; what it did, as JSON text. */
    suspend fun backupRestore(settings: Boolean, folders: Boolean, revokeOld: Boolean): Result<String> = withContext(io) {
        catching { node.backupRestore(settings, folders, revokeOld) }
    }

    /** Drops the restore in progress (the root key and the file are wiped). */
    fun backupForget() = node.backupForget()

    private inline fun <T> catching(f: () -> T): Result<T> = try {
        Result.success(f())
    } catch (e: SznException) {
        Result.failure(e)
    } finally {
        refresh()
    }

    /**
     * Takes the node's state now, without waiting for the listener. The listener may still deliver an older state
     * just after, but it is told of every change, so it ends on the latest one.
     */
    private fun refresh() {
        mutableState.value = node.state()
    }

    companion object {
        private const val TAG = "szn"
        val STOP_TIMEOUT: Duration = 20.seconds

        /** The name this phone gets in the identity's device list. */
        fun deviceLabel(): String = listOfNotNull(Build.MANUFACTURER.takeIf { it.isNotBlank() }, Build.MODEL)
            .joinToString(" ")
            .replaceFirstChar { it.uppercase() }
    }
}

private fun String?.orNullIfEmpty(): String? = this?.takeIf { it.isNotEmpty() }

/** A short text for logs. */
fun NodeState.describe(): String = when (this) {
    is NodeState.NoNode -> "no node"
    is NodeState.Stopped -> "stopped"
    is NodeState.Starting -> "starting"
    is NodeState.Running -> "running at $api"
    is NodeState.Stopping -> "stopping"
    is NodeState.Failed -> "failed: $message"
}

/** Whether the data folder holds a node (an identity is set up). */
val NodeState.isSetUp: Boolean get() = this !is NodeState.NoNode

/** The native client as the API's transport. */
internal class NodeTransport(private val node: SznNode) : ApiTransport {
    override fun send(method: String, path: String, body: String?, limit: Long): RawAnswer {
        val a = try {
            node.request(method, path, body, limit.coerceAtLeast(0).toULong())
        } catch (e: SznException.NotRunning) {
            throw TransportException(ApiResult.NotRunning(e.message.orEmpty()))
        } catch (e: SznException.Unreachable) {
            throw TransportException(ApiResult.Unreachable(e.message.orEmpty()))
        } catch (e: SznException.BadRequest) {
            throw TransportException(ApiResult.BadRequest(e.message.orEmpty()))
        } catch (e: SznException) {
            throw TransportException(ApiResult.Unreachable(e.message.orEmpty()))
        }
        return RawAnswer(a.status.toInt(), a.headers, a.body)
    }
}
