package dev.imkr.app.pane

import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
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
import uniffi.imkr_mobile.PaneCursor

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
            PaneText(PaneShown(text), view, {}, {}, Modifier.size(300.dp, 400.dp))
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

    /**
     * A shell in a pane at the computer's width: its prompt and what is typed
     * after it reach past the screen. The view goes to the cursor, there
     * while at the bottom line; reading above it, the view stays.
     */
    @Test
    fun `at the bottom line the view goes to the cursor, reading above it stays`() {
        val prompt = "codingmachine@codingmachine ~/Development/ai-brain main > "
        val shell = (List(40) { "output line $it" } + (prompt + "echo " + "x".repeat(60))).joinToString("\n")
        var cursor by mutableStateOf<PaneCursor?>(PaneCursor(shell.length.toUInt(), 0u))
        compose.setContent {
            PaneText(PaneShown(AnnotatedString(shell), cursor), view, {}, {}, Modifier.size(300.dp, 400.dp))
        }
        compose.waitForIdle()
        // Some 125 columns at 12 sp, 300 dp shows about 40: moved right to the cursor.
        val atCursor = view.x
        assertTrue("$atCursor", atCursor > 0f)
        // The cursor goes back to the prompt's end (the line was cleared): the view follows it left.
        cursor = PaneCursor(shell.lastIndexOf('>').toUInt() + 2u, 0u)
        compose.waitForIdle()
        assertTrue("${view.x}", view.x in 0f..<atCursor)
        val atPrompt = view.x
        compose.onRoot().performTouchInput { swipeDown() }
        compose.waitForIdle()
        assertTrue("${view.up}", view.up > 0f)
        cursor = PaneCursor(shell.length.toUInt(), 0u)
        compose.waitForIdle()
        assertEquals(atPrompt, view.x)
    }

    /** The rows of pixels with something drawn on them, as a share of the pane's height from its top. */
    private fun drawnRows(): List<Float> {
        val image = compose.onRoot().captureToImage().toPixelMap()
        val background = image[image.width - 1, image.height - 1]
        return (0 until image.height)
            .filter { y -> (0 until image.width).any { x -> image[x, y] != background } }
            .map { it / image.height.toFloat() }
    }

    /**
     * Ctrl-L in a shell (#1828): the old screen went into the history and the prompt is the screen's top row,
     * nothing below it. As a terminal shows it, the prompt is at the top of an empty screen; the old text is
     * in the history above, read by dragging down.
     */
    @Test
    fun `after ctrl-l the prompt is at the top, the old text above it in the history`() {
        val old = List(60) { "old output line $it" }
        val text = (old + "$ ").joinToString("\n")
        val cursor = PaneCursor(text.length.toUInt(), 0u)
        val shown = PaneShown(AnnotatedString(text), cursor, screenTop = 60)
        compose.setContent { PaneText(shown, view, {}, {}, Modifier.size(300.dp, 400.dp)) }
        compose.waitForIdle()
        val drawn = drawnRows()
        assertTrue("nothing drawn", drawn.isNotEmpty())
        // The prompt's row alone: 400 dp hold some 25 rows at 12 sp.
        assertTrue("drawn down to ${drawn.last()} of the height", drawn.last() < 0.1f)
        compose.onRoot().performTouchInput { swipeDown() }
        compose.waitForIdle()
        assertTrue("${view.up}", view.up > 0f)
        assertTrue("the history shows when dragged down", drawnRows().any { it > 0.5f })
    }

    /** Lines [from] to [from] + 199 of a pane's history, as the phone holds them. */
    private fun held(from: Int) = AnnotatedString((from until from + 200).joinToString("\n") { "line $it" })

    @Test
    fun `new lines keep the lines being read in place, at the bottom line the view follows`() {
        var text by mutableStateOf(held(1))
        compose.setContent { PaneText(PaneShown(text), view, {}, {}, Modifier.size(300.dp, 400.dp)) }
        // At the bottom line new text moves the view along.
        text = held(2)
        compose.waitForIdle()
        assertEquals(0f, view.up)
        compose.onRoot().performTouchInput { swipeDown() }
        compose.waitForIdle()
        val reading = view.up
        assertTrue("$reading", reading > 0f)
        // Three lines came, three left at the top: the view moves up by three of them.
        text = held(5)
        compose.waitForIdle()
        val three = view.up - reading
        // And one more by one line.
        text = held(6)
        compose.waitForIdle()
        val one = view.up - reading - three
        assertTrue("$one", one > 0f)
        assertEquals(3 * one, three, 0.01f)
    }
}

private const val WIDE = 220
