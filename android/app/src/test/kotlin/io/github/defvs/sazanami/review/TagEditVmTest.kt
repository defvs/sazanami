package io.github.defvs.sazanami.review

import io.github.defvs.sazanami.api.ApiTransport
import io.github.defvs.sazanami.api.RawAnswer
import io.github.defvs.sazanami.api.SznApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class TagEditVmTest {
    private val main = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(main)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private val tags = """{"files":[{"path":"01.flac","tags":[{"name":"DATE","value":"2026"}]}],"write_tag_fixes":true}"""

    private fun vm(posts: MutableList<String>): TagEditVm {
        val t = ApiTransport { method, _, body, _ ->
            if (method == "POST") posts += body.orEmpty()
            RawAnswer(200, mapOf("content-type" to "application/json"), tags.encodeToByteArray())
        }
        return TagEditVm(SznApi(t, io = Dispatchers.Unconfined), "1", "01.flac")
    }

    @Test
    fun anEditReachesTheNodeAfterItsWait() = runTest(main) {
        val posts = mutableListOf<String>()
        val vm = vm(posts)
        advanceUntilIdle()
        assertEquals("2026", vm.lines.single().value)
        vm.set(0, value = "2026-10-04")
        advanceTimeBy(700)
        runCurrent()
        assertEquals(1, posts.size)
        assertTrue(posts.single(), "2026-10-04" in posts.single())
        // Leaving afterwards has nothing left to send.
        assertTrue(vm.flush())
        assertEquals(1, posts.size)
    }

    @Test
    fun leavingBeforeTheWaitSendsAtOnce() = runTest(main) {
        val posts = mutableListOf<String>()
        val vm = vm(posts)
        advanceUntilIdle()
        vm.set(0, value = "1999")
        assertTrue(vm.flush())
        assertEquals(1, posts.size)
        assertTrue("1999" in posts.single())
        advanceUntilIdle()
        assertEquals(1, posts.size)
    }
}
