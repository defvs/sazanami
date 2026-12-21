package io.github.defvs.sazanami.groups

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Bug hunt (apps, lib): a group's invite dialog. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntLibGroupsTest {
    @get:Rule
    val rule = createComposeRule()

    private fun answer(text: String) = RawAnswer(200, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    /**
     * Invite someone: the link made, then the phone turns. The dialog is back at the name step, the link is lost,
     * and making it again leaves the first invite open (APPS-34).
     */
    @Test
    fun theInviteLinkStaysAfterARotation() {
        var invites = 0
        val api = SznApi(
            ApiTransport { method, _, _, _ ->
                if (method == "POST") {
                    invites++
                    answer("""{"id":"i$invites","name":"Bob","link":"szn-invite-$invites","created_ms":1,"expires_ms":1900000000000,"state":"open"}""")
                } else {
                    answer("""{"id":"g1","name":"Choir"}""")
                }
            },
            io = Dispatchers.Unconfined,
        )
        val tester = StateRestorationTester(rule)
        tester.setContent { MaterialTheme { InviteSteps(api, "g1", onClose = {}) } }
        rule.onNode(hasSetTextAction()).performTextInput("Bob")
        rule.onNodeWithText("Make link").performClick()
        rule.waitForIdle()
        rule.onNodeWithText("szn-invite-1").assertExists()
        tester.emulateSavedInstanceStateRestore()
        rule.waitForIdle()
        rule.onNodeWithText("szn-invite-1").assertExists()
        assertEquals(1, invites)
    }
}
