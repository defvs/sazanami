package io.github.defvs.sazanami.settings

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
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

/** Bug hunt (apps, lib): Settings › Library folders, Add folder. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntLibFoldersUiTest {
    @get:Rule
    val rule = createComposeRule()

    private fun answer(status: Int, text: String) =
        RawAnswer(status, mapOf("content-type" to "application/json"), text.encodeToByteArray())

    private fun api(reply: (method: String, path: String) -> RawAnswer) =
        SznApi(ApiTransport { method, path, _, _ -> reply(method, path) }, io = Dispatchers.Unconfined)

    /**
     * Add folder: a folder picked keeps its grant (and stays installed) when the dialog ends without an add: another
     * folder picked instead, the node's refusal, then Cancel (APPS-38).
     */
    @Test
    fun aFolderPickedAndNotAddedIsGivenBack() {
        val first = "/storage/emulated/0/Music/Old rips"
        val second = "/storage/emulated/0/Music/CDs"
        var next = first
        val unused = mutableListOf<String>()
        var open by mutableStateOf(true)
        val api = api { _, _ -> answer(400, """{"error":"already a library folder"}""") }
        rule.setContent {
            MaterialTheme {
                if (open) {
                    AddFolderDialog(
                        api, emptyList(), onUnused = { unused += it }, onDismiss = { open = false }, onAdded = { open = false },
                        picker = { onPicked -> { _ -> onPicked(Result.success(next)) } },
                    )
                }
            }
        }
        rule.onNodeWithText("Choose…").performClick()
        next = second
        rule.onNodeWithText("Choose…").performClick()
        rule.waitForIdle()
        rule.onNodeWithText("Add").performClick()
        rule.waitForIdle()
        rule.onNodeWithText("Already a library folder").assertExists()
        rule.onNodeWithText("Cancel").performClick()
        rule.waitForIdle()
        assertEquals(listOf(first, second), unused)
    }

    /** Add folder: a folder added keeps its grant. */
    @Test
    fun aFolderAddedKeepsItsGrant() {
        val unused = mutableListOf<String>()
        var open by mutableStateOf(true)
        val api = api { _, _ -> answer(200, "{}") }
        rule.setContent {
            MaterialTheme {
                if (open) {
                    AddFolderDialog(
                        api, emptyList(), onUnused = { unused += it }, onDismiss = { open = false }, onAdded = { open = false },
                        picker = { onPicked -> { _ -> onPicked(Result.success("/storage/emulated/0/Music/CDs")) } },
                    )
                }
            }
        }
        rule.onNodeWithText("Choose…").performClick()
        rule.onNodeWithText("Add").performClick()
        rule.waitForIdle()
        assertEquals(false, open)
        assertEquals(emptyList<String>(), unused)
    }
}
