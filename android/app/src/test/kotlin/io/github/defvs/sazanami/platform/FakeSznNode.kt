package io.github.defvs.sazanami.platform

import io.github.defvs.sazanami.ffi.ApiAnswer
import io.github.defvs.sazanami.ffi.BackupContents
import io.github.defvs.sazanami.ffi.BackupFile
import io.github.defvs.sazanami.ffi.NoHandle
import io.github.defvs.sazanami.ffi.NodeListener
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.ffi.SznException
import io.github.defvs.sazanami.ffi.SznNode

/**
 * A node for JVM tests, with no native library behind it: its state is set by the test ([become]), its API answered
 * by [answer], and the backup calls the tests use answered here. Any other call fails as a node with no Rust object.
 */
class FakeSznNode(initial: NodeState = NodeState.Stopped) : SznNode(NoHandle) {
    @Volatile
    var current: NodeState = initial
    private var listener: NodeListener? = null

    /** The API: (method, path, body) to (status, JSON text). */
    @Volatile
    var answer: (String, String, String?) -> Pair<Int, String> = { _, _, _ -> 200 to "{}" }

    /** Backup calls made, in order. */
    val calls: MutableList<String> = java.util.Collections.synchronizedList(mutableListOf())

    /** What `backupRestore` runs (blocking), then answers. */
    @Volatile
    var onRestore: () -> String = { "{}" }

    @Volatile
    var holdsRoot = false

    var contents: BackupContents? = null

    /** Tells the node's listener, as the native library does from its thread. */
    fun become(s: NodeState) {
        current = s
        listener?.onState(s)
    }

    override fun state(): NodeState = current

    override fun setListener(listener: NodeListener?) {
        this.listener = listener
    }

    override fun start() {}

    override fun stop(timeoutMs: ULong): NodeState = current

    override fun dataDir(): String = "/nonexistent/node"

    override fun setSystemBackup(path: String?) {}

    override fun request(method: String, path: String, body: String?, limit: ULong): ApiAnswer {
        if (current !is NodeState.Running) throw SznException.NotRunning("The node is not running.")
        val (status, text) = answer(method, path, body)
        return ApiAnswer(status.toUShort(), mapOf("content-type" to "application/json"), text.encodeToByteArray())
    }

    override fun backupHoldsRoot(): Boolean = holdsRoot

    override fun backupLoadPath(path: String): BackupFile {
        calls += "load"
        return BackupFile("id", "fp", 1234u)
    }

    override fun backupOpenHeld(): BackupContents {
        calls += "open"
        return contents ?: throw SznException.Failed("no contents")
    }

    override fun backupRestore(settings: Boolean, folders: Boolean, revokeOld: Boolean): String {
        calls += "restore"
        return onRestore().also { calls += "restored" }
    }

    override fun backupForget() {
        calls += "forget"
        holdsRoot = false
    }
}
