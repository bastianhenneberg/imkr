package dev.imkr.app.pane

import androidx.compose.foundation.layout.size
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode

/**
 * A pane at the computer's width, wider than the phone: "Phone size" off.
 * Native graphics: only they measure text.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PaneTextTest {
    @get:Rule val compose = createComposeRule()

    private val view = PaneView()

    private fun show() =
        compose.setContent {
            val text = AnnotatedString(List(30) { "$it ".padEnd(WIDE, '-') }.joinToString("\n"))
            PaneText(text, view, {}, Modifier.size(300.dp, 400.dp))
        }

    @Test
    fun `a wide pane is shown readable and moved sideways`() {
        show()
        compose.onRoot().performTouchInput { swipeLeft() }
        compose.waitForIdle()
        // Still at the size it is read at, moved to the right part of its lines.
        assertEquals(1f, view.zoom)
        assertTrue("${view.x}", view.x > 0f)
    }

    @Test
    fun `a double tap shows the whole width, another the readable size`() {
        show()
        compose.onRoot().performTouchInput { doubleClick() }
        compose.waitForIdle()
        // 220 columns at 12 sp are some 1600 dp: a fifth or so of that in 300 dp.
        assertTrue("${view.zoom}", view.zoom in 0.1f..0.3f)
        compose.mainClock.advanceTimeBy(1_000)
        compose.onRoot().performTouchInput { doubleClick() }
        compose.waitForIdle()
        assertEquals(1f, view.zoom)
    }
}

private const val WIDE = 220
