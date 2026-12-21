package io.github.defvs.sazanami.review

import io.github.defvs.sazanami.api.ApiJson
import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class HuntDlReviewTest {
    private val main = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(main)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun view(title: String) =
        """{"id":1,"path":"/storage/emulated/0/Music/Rel","state":"ready","release":{"kind":"cd","title":"$title","artist":"A"}}"""

    private fun ok(json: String) = RawAnswer(200, mapOf("content-type" to "application/json"), json.encodeToByteArray())

    /**
     * APPS-10. A field's text is taken out of `pending` before the edit is sent, so while the POST is out the field shows
     * the node's old value: the cursor is pulled back to the old text's end, and a key typed in that moment is applied
     * to the old text. Here the user typed "Old Deluxe", paused, then typed " 2" while the edit was being sent: the
     * title ends up "Old 2", "Deluxe" lost.
     */
    @Test
    fun hunt_APPS10_aFieldKeepsWhatWasTypedWhileItIsSent() = runTest(main) {
        var title = "Old"
        var shownDuringSend: String? = null
        lateinit var vm: ReviewVm
        val t = ApiTransport { method, path, body, _ ->
            ok(
                when {
                    method == "POST" && path == "/api/import/1/edit" -> {
                        if (shownDuringSend == null) {
                            shownDuringSend = vm.fieldNow("title")
                            // A key typed now: the text field hands the text it shows, plus the key.
                            vm.fieldEdited("title", vm.fieldNow("title") + " 2")
                        }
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
        vm = ReviewVm(SznApi(t, io = Dispatchers.Unconfined), "1")
        advanceUntilIdle()
        assertEquals("Old", vm.fieldNow("title"))
        vm.fieldEdited("title", "Old Deluxe")
        advanceTimeBy(701)
        runCurrent()
        advanceUntilIdle()
        assertEquals("Old Deluxe", shownDuringSend)
        assertEquals("Old Deluxe 2", title)
    }

    /**
     * APPS-21. Signing runs in the screen's scope. A rotation (or any configuration change) while the node signs cancels
     * it after the node has signed: `signing` stays true in the view model, which outlives the screen, so the review
     * comes back with every control disabled and a spinner on Sign that never stops, and no word that it was signed.
     */
    @Test
    fun hunt_APPS21_aSigningCutShortDoesNotLeaveTheReviewSigning() = runTest(main) {
        var screen: Job? = null
        var signed = 0
        val t = ApiTransport { method, path, _, _ ->
            ok(
                when {
                    method == "POST" && path == "/api/import/1/sign" -> {
                        signed++
                        // The activity is recreated while the node signs.
                        screen?.cancel()
                        """{"entry":"${"e".repeat(64)}","rewritten":[]}"""
                    }
                    path == "/api/import/1" -> view("Old")
                    path == "/api/import/1/tags" -> """{"files":[]}"""
                    else -> "{}"
                },
            )
        }
        val vm = ReviewVm(SznApi(t, io = StandardTestDispatcher(testScheduler)), "1")
        advanceUntilIdle()
        assertTrue(vm.canSign)
        screen = launch { vm.sign() }
        advanceUntilIdle()
        assertEquals(1, signed)
        assertFalse("the review is left signing", vm.signing)
    }

    /** APPS-21, the first start's review: the same with its signing, which keeps Sign and Skip disabled for good. */
    @Test
    fun hunt_APPS21_aSetupSigningCutShortDoesNotLeaveTheReviewSigning() = runTest(main) {
        var screen: Job? = null
        var signed = 0
        val t = ApiTransport { method, path, _, _ ->
            ok(
                when {
                    method == "POST" && path == "/api/import/1/sign" -> {
                        signed++
                        screen?.cancel()
                        """{"entry":"${"e".repeat(64)}","rewritten":[]}"""
                    }
                    path == "/api/import/1" -> view("Old")
                    path == "/api/import/1/tags" -> """{"files":[]}"""
                    else -> "{}"
                },
            )
        }
        val vm = ReviewVm(SznApi(t, io = StandardTestDispatcher(testScheduler)), "1")
        advanceUntilIdle()
        screen = launch { vm.signPlain() }
        advanceUntilIdle()
        assertEquals(1, signed)
        assertFalse("the review is left signing", vm.signing)
    }

    /** APPS-21: the screens sign in the view model, which a rotation leaves running; the screen then shows the outcome. */
    @Test
    fun aSigningRunsInTheViewModel() = runTest(main) {
        var signed = 0
        val t = ApiTransport { method, path, _, _ ->
            ok(
                when {
                    method == "POST" && path == "/api/import/1/sign" -> {
                        signed++
                        """{"entry":"${"e".repeat(64)}","rewritten":[]}"""
                    }
                    path == "/api/import/1" -> view("Old")
                    path == "/api/import/1/tags" -> """{"files":[]}"""
                    else -> "{}"
                },
            )
        }
        val vm = ReviewVm(SznApi(t, io = StandardTestDispatcher(testScheduler)), "1")
        advanceUntilIdle()
        var after = 0
        vm.signHere { after++ }
        vm.signHere { after++ }
        advanceUntilIdle()
        assertEquals(1, signed)
        assertEquals(1, after)
        assertEquals("Old", vm.signed?.title)
        assertFalse(vm.signing)
        vm.signedShown()
        assertEquals(null, vm.signed)

        val setup = ReviewVm(SznApi(t, io = StandardTestDispatcher(testScheduler)), "1")
        advanceUntilIdle()
        setup.signPlainHere()
        advanceUntilIdle()
        assertEquals(2, signed)
        assertTrue(setup.signedPlain)
        assertFalse(setup.signing)
    }
}
