package io.github.defvs.sazanami.api

import android.os.ParcelFileDescriptor
import io.github.defvs.sazanami.ffi.Identity
import io.github.defvs.sazanami.ffi.NewIdentity
import io.github.defvs.sazanami.ffi.NoHandle
import io.github.defvs.sazanami.ffi.NodeListener
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.ffi.SznException
import io.github.defvs.sazanami.ffi.SznNode
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

/**
 * Bug hunt (apps, lib): the node calls made right after a picker (APPS-14). A picker kept open a while stops the
 * node (NodeKeeper); back in the app it is starting again, and the call fails "The node is not running.".
 */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntLibNodeTest {
    /** A node that answers only while running, as crates/szn-mobile does (its client is None until then). */
    private class FakeNode : SznNode(NoHandle) {
        @Volatile var now: NodeState = NodeState.Starting
        private var listener: NodeListener? = null

        fun becomes(s: NodeState) {
            now = s
            listener?.onState(s)
        }

        private fun mustRun() {
            if (now !is NodeState.Running) throw SznException.NotRunning("The node is not running.")
        }

        override fun state(): NodeState = now

        override fun setListener(listener: NodeListener?) {
            this.listener = listener
        }

        override fun addNewIdentity(rootKeyFd: Int, passphrase: String?, label: String?): NewIdentity {
            mustRun()
            return NewIdentity(Identity("szn1new", "AB12", "szd1new"), "amber basil cedar")
        }

        override fun addIdentityFromWords(words: String, rootKeyFd: Int?, passphrase: String?, label: String?): Identity {
            mustRun()
            return Identity("szn1old", "CD34", "szd1old")
        }

        override fun addIdentityFromKeyFile(rootKeyFd: Int, passphrase: String?, label: String?): Identity {
            mustRun()
            return Identity("szn1old", "CD34", "szd1old")
        }

        override fun revokeDevice(identity: String, device: String, rootKeyFd: Int, passphrase: String?): ULong {
            mustRun()
            return 1UL
        }
    }

    /** A document picked: its descriptor is handed to the node (detached), which Robolectric cannot do itself. */
    private class Picked(base: ParcelFileDescriptor) : ParcelFileDescriptor(base) {
        override fun detachFd(): Int = 99
    }

    private fun picked(): ParcelFileDescriptor {
        val f = File.createTempFile("picked", ".sznkey").apply { deleteOnExit() }
        return Picked(ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_WRITE))
    }

    /** Runs [call] while the node is starting, then lets the node run; the call's outcome. */
    private fun <T> afterAPicker(call: suspend NodeController.() -> Result<T>): Result<T> = runBlocking {
        val node = FakeNode()
        val c = NodeController(node, io = Dispatchers.Unconfined)
        val r = async(start = CoroutineStart.UNDISPATCHED) { c.call() }
        node.becomes(NodeState.Running("http://127.0.0.1:1"))
        r.await()
    }

    @Test
    fun aNewIdentityWaitsForTheNode() {
        assertEquals("szn1new", afterAPicker { addNewIdentity(picked()) }.getOrThrow().identity.identity)
    }

    @Test
    fun anIdentityFromWordsWaitsForTheNode() {
        assertEquals("szn1old", afterAPicker { addIdentityFromWords("amber basil cedar", picked()) }.getOrThrow().identity)
    }

    @Test
    fun anIdentityFromItsFileWaitsForTheNode() {
        assertEquals("szn1old", afterAPicker { addIdentityFromKeyFile(picked()) }.getOrThrow().identity)
    }

    @Test
    fun aRevokeWaitsForTheNode() {
        assertEquals(1L, afterAPicker { revokeDevice("szn1old", "szd1lost", picked()) }.getOrThrow())
    }
}
