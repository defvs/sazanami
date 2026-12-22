package io.github.defvs.sazanami.review

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import io.github.defvs.sazanami.nav.rememberNavigator
import kotlinx.coroutines.Dispatchers
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The first start's review of a rip, against a fake node. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class SetupReviewUiTest {
    @get:Rule
    val rule = createComposeRule()

    private fun view(title: String) =
        """{"id":1,"path":"/storage/emulated/0/Music/Rel","state":"ready","release":{"kind":"cd","title":"$title","artist":"A"}}"""

    private fun ok(json: String) = RawAnswer(200, mapOf("content-type" to "application/json"), json.encodeToByteArray())

    /**
     * APPS-15. The user opens Edit, corrects the title, then presses the page's Sign instead of the editor's Save: the
     * record is signed with the title the node has, the correction dropped, and the setup moves on.
     */
    @Test
    fun signWaitsForTheEditorOpen() {
        var title = "Old"
        val signed = mutableListOf<String>()
        val t = ApiTransport { method, path, body, _ ->
            ok(
                when {
                    method == "POST" && path == "/api/import/1/sign" -> {
                        signed += title
                        """{"entry":"${"e".repeat(64)}","rewritten":[]}"""
                    }
                    method == "POST" && path == "/api/import/1/edit" -> {
                        val set = ApiJson.parseToJsonElement(body!!).jsonObject["set"]!!.jsonObject
                        set["title"]?.jsonPrimitive?.content?.let { title = it }
                        view(title)
                    }
                    path == "/api/import/1" -> view(title)
                    path == "/api/import/1/tags" -> """{"files":[]}"""
                    else -> "{}"
                },
            )
        }
        val vm = ReviewVm(SznApi(t, io = Dispatchers.Unconfined), "1")
        var done = 0
        rule.setContent {
            MaterialTheme { SetupReviewPage(rememberNavigator(), vm, onDone = { done++ }) }
        }
        rule.onNodeWithTag("setup-review-edit").performClick()
        rule.onNode(hasText("Old") and hasSetTextAction()).performTextReplacement("New")
        rule.onNodeWithTag("setup-review-sign").assertIsNotEnabled()
        rule.onNodeWithText("Save").performScrollTo().performClick()
        rule.waitForIdle()
        rule.onNodeWithTag("setup-review-sign").assertIsEnabled().performClick()
        rule.waitForIdle()
        assertEquals(listOf("New"), signed)
        assertEquals(1, done)
    }
}
