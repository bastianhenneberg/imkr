package dev.imkr.app.pane

import android.content.ClipboardManager
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.TextToolbar
import androidx.compose.ui.platform.TextToolbarStatus
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipe
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.imkr.app.ui.Honey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PaneCells

/**
 * Text in a pane is marked with a long press, its ends moved by their
 * handles, and copied from the phone's menu over it, as in a text field.
 * Native graphics: only they measure text.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PaneMarkingTest {
    @get:Rule val compose = createComposeRule()

    private val view = PaneView()
    private val toolbar = MenuSeen()
    private var shown by mutableStateOf(PaneShown(TEXT))
    private val wheel = mutableListOf<Int>()

    private fun show() =
        compose.setContent {
            CompositionLocalProvider(LocalTextToolbar provides toolbar) {
                PaneText(shown, view, {}, { wheel += it }, Modifier.size(300.dp, 400.dp))
            }
        }

    /** A line's height on screen, in pixels: 12 sp lines 1.2 high. */
    private val line get() = with(compose.density) { (12 * 1.2).sp.toPx() }

    /** A long press at the start of line [index]. */
    private fun pressLine(index: Int) {
        compose.onRoot().performTouchInput { longClick(Offset(2f, line * (index + 0.5f))) }
        compose.waitForIdle()
    }

    private fun clipboard(): String? =
        RuntimeEnvironment
            .getApplication()
            .getSystemService(ClipboardManager::class.java)
            .primaryClip
            ?.getItemAt(0)
            ?.text
            ?.toString()

    private fun copy() {
        val copy = toolbar.copy
        assertNotNull("no Copy in the menu", copy)
        copy!!()
        compose.waitForIdle()
    }

    @Test
    fun `a long press marks the word, Copy puts it on the clipboard and ends the marking`() {
        show()
        pressLine(1)
        assertEquals(TextToolbarStatus.Shown, toolbar.status)
        assertNotNull(toolbar.selectAll)
        compose.onNodeWithTag(MARK_START_TAG).assertExists()
        compose.onNodeWithTag(MARK_END_TAG).assertExists()
        copy()
        assertEquals("/home/me/notes.txt", clipboard())
        assertEquals(TextToolbarStatus.Hidden, toolbar.status)
        compose.onNodeWithTag(MARK_END_TAG).assertDoesNotExist()
    }

    /**
     * Bastian's case: a link from Claude's answer, which Claude Code broke
     * over three lines itself (as measured in a pane 60 columns wide). A
     * long press on its middle line marks it whole; Copy is one tap.
     */
    @Test
    fun `a long press on a link Claude broke over lines copies the whole link`() {
        shown = PaneShown(CLAUDE)
        show()
        // Some columns into the middle line, past its indent.
        compose.onRoot().performTouchInput { longClick(Offset(line * 2, line * 1.5f)) }
        compose.waitForIdle()
        copy()
        assertEquals(LINK, clipboard())
    }

    @Test
    fun `marked text is drawn on honey, its handles in honey`() {
        show()
        val before = honey()
        assertEquals("no cursor, nothing in honey yet", 0, before.handles)
        pressLine(0)
        val after = honey()
        assertTrue("handles: ${after.handles}", after.handles > 0)
        assertTrue("marked: ${after.marked}", after.marked > before.marked)
    }

    @Test
    fun `the end's handle dragged a line down takes that line, without the blanks at its end`() {
        show()
        pressLine(0)
        compose.onNodeWithTag(MARK_END_TAG).performTouchInput {
            // A line down and far right: the end of the next line.
            swipe(center, center + Offset(width * 4f, line))
        }
        compose.waitForIdle()
        assertEquals("the menu is back once the handle is let go", TextToolbarStatus.Shown, toolbar.status)
        copy()
        assertEquals("first\n/home/me/notes.txt", clipboard())
    }

    @Test
    fun `Select all takes the whole text, not the blank lines under it on screen`() {
        // The screen begins at the last line: blank lines fill the phone's rows under it.
        shown = PaneShown(TEXT, screenTop = TEXT.lines().size - 1)
        show()
        pressLine(0)
        toolbar.selectAll!!()
        compose.waitForIdle()
        assertNull("all marked: no Select all", toolbar.selectAll)
        copy()
        assertEquals(TEXT.lines().joinToString("\n") { it.trimEnd() }, clipboard())
    }

    @Test
    fun `wide chars are copied whole, once each`() {
        val text = "中文🌍 ok"
        shown = PaneShown(text, cells = listOf(PaneCells(0u, 1u, 2u), PaneCells(1u, 2u, 2u), PaneCells(2u, 4u, 2u)))
        show()
        pressLine(0)
        copy()
        assertEquals("中文🌍", clipboard())
    }

    @Test
    fun `while marked, the text stands still and a drag past it does not scroll the program`() {
        show()
        pressLine(0)
        shown = PaneShown("new output\n$TEXT")
        compose.waitForIdle()
        assertEquals(AnnotatedString(TEXT), said())
        compose.onRoot().performTouchInput { swipeDown() }
        compose.waitForIdle()
        assertEquals(emptyList<Int>(), wheel)
        copy()
        assertEquals("first", clipboard())
        // Done: the new text shows.
        assertEquals(AnnotatedString("new output\n$TEXT"), said())
    }

    @Test
    fun `a tap ends the marking, the menu with it`() {
        show()
        pressLine(0)
        compose.onRoot().performTouchInput { click(Offset(width / 2f, height - 4f)) }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
        assertEquals(TextToolbarStatus.Hidden, toolbar.status)
        compose.onNodeWithTag(MARK_START_TAG).assertDoesNotExist()
        assertEquals(1f, view.zoom)
    }

    /** The text the pane says to a screen reader: the text shown. */
    private fun said() =
        compose
            .onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.Text), useUnmergedTree = true)
            .fetchSemanticsNode()
            .config[SemanticsProperties.Text]
            .first()

    /**
     * Pixels exactly in honey (the handles), and others of its hue on the
     * first line, above where the handles hang (honey behind text: marked).
     */
    private class Honeyed(
        val handles: Int,
        val marked: Int,
    )

    private fun honey(): Honeyed {
        val image = compose.onRoot().captureToImage().toPixelMap()
        val firstLine = line.toInt() - 1
        var handles = 0
        var marked = 0
        for (x in 0 until image.width) {
            for (y in 0 until image.height) {
                val pixel = image[x, y]
                when {
                    pixel == Honey.accent -> handles++
                    y < firstLine && pixel.red - pixel.blue > HONEY_HUE -> marked++
                }
            }
        }
        return Honeyed(handles, marked)
    }

    /** The phone's menu over marked text, as the pane asks for it. */
    private class MenuSeen : TextToolbar {
        var copy: (() -> Unit)? = null
        var selectAll: (() -> Unit)? = null
        override var status = TextToolbarStatus.Hidden

        override fun showMenu(
            rect: Rect,
            onCopyRequested: (() -> Unit)?,
            onPasteRequested: (() -> Unit)?,
            onCutRequested: (() -> Unit)?,
            onSelectAllRequested: (() -> Unit)?,
        ) {
            copy = onCopyRequested
            selectAll = onSelectAllRequested
            status = TextToolbarStatus.Shown
        }

        override fun hide() {
            copy = null
            selectAll = null
            status = TextToolbarStatus.Hidden
        }
    }
}

private const val TEXT = "first   \n/home/me/notes.txt  \nthird line"

/** How much redder than blue a pixel is in honey; grey text and the dark background are not. */
private const val HONEY_HUE = 0.3f

/** A link as Claude Code broke it in a pane 60 columns wide (measured), the rule under it full width. */
private val CLAUDE =
    listOf(
        "\u23FA Here it is (see https://github.com/peppermint-digital/imkr",
        "  /blob/main/android/app/src/main/java/dev/imkr/app/pane/Pan",
        "  eText.kt?probe=wrapped-link-0123456789abcdefghij-end).",
        "",
        "\u2500".repeat(60),
    ).joinToString("\n")

private const val LINK =
    "https://github.com/peppermint-digital/imkr/blob/main/android/app/src/main/java/dev/imkr/app/pane/" +
        "PaneText.kt?probe=wrapped-link-0123456789abcdefghij-end"
