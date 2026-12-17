package io.github.defvs.sazanami

import android.os.ParcelFileDescriptor
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.defvs.sazanami.api.ApiResult
import io.github.defvs.sazanami.api.isSetUp
import io.github.defvs.sazanami.core.AppServices
import io.github.defvs.sazanami.ffi.NodeState
import io.github.defvs.sazanami.ffi.checkRecoveryWords
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import kotlin.time.Duration.Companion.seconds

/**
 * On a device: the app's node set up with a new identity (on a fresh install), started, and its API answering
 * through the wrapper.
 */
@RunWith(AndroidJUnit4::class)
class SmokeTest {
    @Test
    fun identityNodeAndApi() = runBlocking {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val services = AppServices.of(context)
        val node = services.node

        if (!node.state.value.isSetUp) {
            val key = File(context.cacheDir, "smoke-root.key").apply { delete() }
            val fd = ParcelFileDescriptor.open(key, ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_WRITE_ONLY)
            val made = node.createIdentity(fd, passphrase = "smoke test", label = "Smoke test").getOrThrow()
            assertTrue(made.identity.identity.startsWith("szn1"))
            assertEquals(24, made.words.trim().split(Regex("\\s+")).size)
            checkRecoveryWords(made.words)
            assertTrue("the root key file is written", key.length() > 0)
            key.delete()
        }
        assertTrue(node.state.value.isSetUp)

        node.start()
        val state = node.awaitStarted(90.seconds)
        assertTrue("node state: $state", state is NodeState.Running)

        val status = services.api.status()
        assertTrue("status: $status", status is ApiResult.Ok)
        val s = (status as ApiResult.Ok).value
        assertTrue(s.identity.startsWith("szn1"))
        assertTrue(s.net?.running == true)

        // A wrong route is the node's own refusal, not a transport failure.
        val missing = services.api.get<kotlinx.serialization.json.JsonObject>("/api/no-such-route")
        assertTrue("missing: $missing", missing is ApiResult.Refused && missing.status == 404)
    }
}
