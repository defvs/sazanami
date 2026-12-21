package io.github.defvs.sazanami.settings

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.performTouchInput
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Bug hunt (apps, lib): Settings › Follows, the order. */
@RunWith(RobolectricTestRunner::class)
@Config(application = android.app.Application::class, sdk = [36])
class HuntLibFollowsUiTest {
    @get:Rule
    val rule = createComposeRule()

    /**
     * Settings › Follows: after a drop, the list read again (here with a follow added meanwhile); a row dragged then
     * moves an old copy of the list, so nothing moves on screen and the order sent leaves the new follow out (or
     * holds one unfollowed since, which the node refuses) (APPS-28).
     */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun aDragAfterTheListChangedSendsTheWholeOrder() {
        val a = UserRow(key = "szn1a", name = "Ana", records = 1)
        val b = UserRow(key = "szn1b", name = "Ben", records = 2)
        val c = UserRow(key = "szn1c", name = "Cyd", records = 3)
        val d = UserRow(key = "szn1d", name = "Dee", records = 4)
        var rows by mutableStateOf(listOf(a, b, c))
        val sent = mutableListOf<List<String>>()
        rule.setContent { MaterialTheme { ReorderableFollowed(rows, onOrder = { sent.add(it) }, onOpen = {}, onMenu = {}) } }

        dragDown(0)
        assertEquals(listOf("szn1b", "szn1a", "szn1c"), sent.last())
        rows = listOf(b, a, c, d)
        rule.waitForIdle()

        dragDown(1)
        assertEquals(listOf("szn1b", "szn1c", "szn1a", "szn1d"), sent.last())
    }

    /** Drags the [index]th row's handle down by one row (a long press, then the move). */
    private fun dragDown(index: Int) {
        val handles = rule.onAllNodesWithContentDescription("Drag to reorder", useUnmergedTree = true)
        val step = handles[1].fetchSemanticsNode().boundsInRoot.center.y - handles[0].fetchSemanticsNode().boundsInRoot.center.y
        handles[index].performTouchInput {
            down(center)
            advanceEventTime(viewConfiguration.longPressTimeoutMillis + 100)
            repeat(4) { moveBy(Offset(0f, step * 0.3f)) }
            up()
        }
        rule.waitForIdle()
    }
}
