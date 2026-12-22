package io.github.defvs.sazanami.settings

import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.activity.compose.LocalActivityResultRegistryOwner
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.ActivityResultRegistryOwner
import androidx.activity.result.contract.ActivityResultContract
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.core.app.ActivityOptionsCompat
import androidx.test.core.app.ApplicationProvider
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.ffi.Identity
import io.github.defvs.sazanami.ffi.NewIdentity
import io.github.defvs.sazanami.setup.IdentityActions
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

/** Bug hunt (apps, lib): Settings' identity and profile pages. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntLibIdentityUiTest {
    @get:Rule
    val rule = createComposeRule()

    private fun answer(status: Int, text: String) =
        RawAnswer(status, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    private fun api(reply: (method: String, path: String) -> RawAnswer) =
        SznApi(ApiTransport { method, path, _, _ -> reply(method, path) }, io = Dispatchers.Unconfined)

    /** Android's pickers answered at once with [result]. */
    private fun pickers(result: () -> Any?): ActivityResultRegistryOwner {
        val registry = object : ActivityResultRegistry() {
            override fun <I, O> onLaunch(
                requestCode: Int,
                contract: ActivityResultContract<I, O>,
                input: I,
                options: ActivityOptionsCompat?,
            ) {
                @Suppress("UNCHECKED_CAST")
                dispatchResult(requestCode, result() as O)
            }
        }
        return object : ActivityResultRegistryOwner {
            override val activityResultRegistry: ActivityResultRegistry = registry
        }
    }

    /**
     * Settings › Identity › Add identity › New identity: the recovery words are shown once, and turning the phone
     * (any configuration change) loses them: the page then says they are gone (APPS-1).
     */
    @Test
    fun theNewIdentitysWordsStayAfterARotation() {
        val words = "amber basil cedar delta ember fable gamut harbor ivory jasper kettle lumen " +
            "maple nectar orbit pepper quartz raven sable thistle umber velvet willow yarrow"
        val keyFile = File.createTempFile("root", ".sznkey").apply { deleteOnExit() }
        val actions = object : IdentityActions {
            override suspend fun create(file: ParcelFileDescriptor, passphrase: String?): Result<NewIdentity> {
                file.close()
                return Result.success(NewIdentity(Identity("szn1new", "AB12 CD34", "szd1new"), words))
            }

            override suspend fun fromWords(words: String, file: ParcelFileDescriptor?, passphrase: String?): Result<Identity> =
                Result.failure(IllegalStateException("not here"))

            override suspend fun fromFile(file: ParcelFileDescriptor, passphrase: String?): Result<Identity> =
                Result.failure(IllegalStateException("not here"))
        }
        val owner = pickers { Uri.fromFile(keyFile) }
        val tester = StateRestorationTester(rule)
        tester.setContent {
            CompositionLocalProvider(LocalActivityResultRegistryOwner provides owner) {
                MaterialTheme { AddIdentityPages(api { _, _ -> answer(200, "{}") }, actions, onClose = {}) }
            }
        }
        rule.onNodeWithText("New identity").performClick()
        rule.onNodeWithText("Browse…").performClick()
        rule.onNodeWithText("Create").performClick()
        rule.waitForIdle()
        rule.onNodeWithText("quartz").assertExists()
        tester.emulateSavedInstanceStateRestore()
        rule.onNodeWithText("quartz").assertExists()
        rule.onNodeWithText("The words are gone", substring = true).assertDoesNotExist()
    }

    /** Settings › Profile: a name typed and not saved yet is lost when the phone turns (APPS-35). */
    @Test
    fun profileEditsStayAfterARotation() {
        val api = api { _, _ -> answer(200, """{"name":"Mika","about":"Field recordings"}""") }
        val me = IdentityRow(key = "szn1me", fp = "AB12", name = "Mika", main = true)
        var editor: ProfileEditor? = null
        val tester = StateRestorationTester(rule)
        tester.setContent { editor = rememberProfileEditor(api, me) }
        rule.waitForIdle()
        assertEquals("Mika", editor?.name)
        editor!!.name = "Mika K."
        tester.emulateSavedInstanceStateRestore()
        rule.waitForIdle()
        assertEquals("Mika K.", editor?.name)
        assertEquals(true, editor?.changed)
    }

    /** A picture picked that cannot be read (a cloud photo not downloaded, a damaged file): nothing is said (APPS-39). */
    @Test
    fun aPictureThatCannotBeReadSaysSo() {
        val editor = ProfileEditor(api { _, _ -> answer(200, "{}") }, null)
        rule.setContent { MaterialTheme { editor.Fields() } }
        val context = ApplicationProvider.getApplicationContext<Context>()
        runBlocking { editor.takePicture(context, Uri.fromFile(File("/nonexistent/picture.jpg"))) }
        rule.onNodeWithText("The picture could not be read.").assertExists()
    }
}
