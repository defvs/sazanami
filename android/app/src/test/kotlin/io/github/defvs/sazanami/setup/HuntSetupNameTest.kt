package io.github.defvs.sazanami.setup

import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.settings.ProfileEditor
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Bug hunt (apps): the first start's name step. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntSetupNameTest {
    @get:Rule
    val rule = createComposeRule()

    private val api = SznApi(
        ApiTransport { _, _, _, _ ->
            RawAnswer(200, mapOf("content-type" to "application/json"), """{"name":"Mika"}""".encodeToByteArray())
        },
        io = Dispatchers.Unconfined,
    )

    /** First start › name: a name typed and not saved yet is lost when the phone turns (as APPS-35 in Settings). */
    @Test
    fun theNameTypedStaysAfterARotation() {
        var editor: ProfileEditor? = null
        val tester = StateRestorationTester(rule)
        tester.setContent { editor = rememberSetupProfile(api) }
        rule.waitForIdle()
        assertEquals("Mika", editor?.name)
        rule.runOnIdle { editor!!.name = "Mika K." }
        rule.waitForIdle()
        tester.emulateSavedInstanceStateRestore()
        rule.waitForIdle()
        assertEquals("Mika K.", editor?.name)
        assertEquals(true, editor?.changed)
    }

    /** A name not typed is the node's, read again after the rotation. */
    @Test
    fun theNodesNameStaysWhenNothingWasTyped() {
        var editor: ProfileEditor? = null
        val tester = StateRestorationTester(rule)
        tester.setContent { editor = rememberSetupProfile(api) }
        rule.waitForIdle()
        tester.emulateSavedInstanceStateRestore()
        rule.waitForIdle()
        assertEquals("Mika", editor?.name)
        assertEquals(false, editor?.changed)
    }
}
