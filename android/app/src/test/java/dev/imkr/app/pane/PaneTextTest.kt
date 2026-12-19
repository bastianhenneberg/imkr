package dev.imkr.app.pane

import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import dev.imkr.app.LookFixture
import dev.imkr.app.ui.Honey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneSpan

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
            val text = List(30) { "$it ".padEnd(WIDE, '-') }.joinToString("\n")
            PaneText(PaneShown(text), view, {}, {}, Modifier.size(300.dp, 400.dp))
        }

    /**
     * 300 dp wide, 8 dp left and right for the margins: the columns are those of 284 dp, two fewer than the
     * whole width's (its cells measured as the pane measures them, in [STYLE]); the rows are the whole height's.
     */
    @Test
    fun `the columns that fit are counted between the margins`() {
        var fit: PaneFit? = null
        var cell = Size.Zero
        compose.setContent {
            val block = List(CELLS) { "M".repeat(CELLS) }.joinToString("\n")
            val measured = rememberTextMeasurer().measure(block, STYLE, softWrap = false)
            cell = Size(measured.size.width / CELLS.toFloat(), measured.size.height / CELLS.toFloat())
            PaneText(PaneShown("x"), view, { fit = it }, {}, Modifier.size(300.dp, 400.dp))
        }
        compose.waitForIdle()
        val (width, height) = with(compose.density) { 300.dp.toPx() to 400.dp.toPx() }
        val between = width - 2 * with(compose.density) { PaneMargin.toPx() }
        assertEquals(phoneFit(Size(between, height), cell), fit)
        assertTrue("the margins take whole columns", phoneFit(Size(width, height), cell).cols > (fit?.cols ?: 0u))
    }

    @Test
    fun `the margin is the one both apps keep`() {
        assertEquals(LookFixture.margins.getValue("pane"), PaneMargin.value)
    }

    @Test
    fun `the text is drawn inside the margins, the margins stay the background`() {
        // Every line full to its last column: text up to the right margin, none in it.
        compose.setContent {
            val text = List(30) { "M".repeat(WIDE) }.joinToString("\n")
            PaneText(PaneShown(text), view, {}, {}, Modifier.size(300.dp, 400.dp))
        }
        val pixels = compose.onRoot().captureToImage().toPixelMap()
        val margin = with(compose.density) { PaneMargin.toPx() }.toInt()
        // Nothing is drawn behind the text: the top left corner shows what is under it.
        val nothing = pixels[0, 0]
        val drawn = { x: Int -> (0 until pixels.height).any { pixels[x, it] != nothing } }
        assertTrue("left margin", (0 until margin - 1).none(drawn))
        assertTrue("right margin", (pixels.width - margin + 1 until pixels.width).none(drawn))
        assertTrue("text right of the left margin", (margin until margin * 2).any(drawn))
        assertTrue("text left of the right margin", (pixels.width - margin * 2 until pixels.width - margin).any(drawn))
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
            PaneText(PaneShown(shell, cursor), view, {}, {}, Modifier.size(300.dp, 400.dp))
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

    /**
     * The cursor after ten CJK chars, two columns each, stands in column 20,
     * where it stands after twenty letters: its offset in the text is not
     * its offset among the blanks the wide chars are laid out as.
     */
    @Test
    fun `the cursor after wide chars stands in its column`() {
        var shown by mutableStateOf(PaneShown("ab".repeat(WIDE_CHARS), PaneCursor(2u * WIDE_CHARS.toUInt(), 0u)))
        compose.setContent { PaneText(shown, view, {}, {}, Modifier.size(300.dp, 400.dp)) }
        compose.waitForIdle()
        val afterLetters = blockLeft()
        val cells = List(WIDE_CHARS) { PaneCells(it.toUInt(), it.toUInt() + 1u, 2u) }
        shown = PaneShown("\u4E2D".repeat(WIDE_CHARS), PaneCursor(WIDE_CHARS.toUInt(), 0u), cells = cells)
        compose.waitForIdle()
        assertEquals(afterLetters, blockLeft())
    }

    /**
     * A Powerline arrow between two segments of a prompt fills its cell as a
     * terminal draws it: as tall as the segments' bars, from the left edge of
     * its cell, so it joins them without a step. Drawn as text at a cell's
     * width it stood short and low.
     */
    @Test
    fun `a powerline arrow is as tall as the bars it joins`() {
        val text = "ab \uE0B0 cd"
        val spans =
            listOf(
                PaneSpan(0u, 3u, null, GREEN, bold = false, italic = false, underline = false),
                PaneSpan(3u, 4u, RED, BLUE, bold = false, italic = false, underline = false),
                PaneSpan(4u, 7u, null, BLUE, bold = false, italic = false, underline = false),
            )
        compose.setContent { PaneText(PaneShown(text, spans = spans), view, {}, {}, Modifier.size(300.dp, 400.dp)) }
        compose.waitForIdle()
        val (greenLeft, barTop, greenRight, barBottom) = box(GREEN)
        val (arrowLeft, arrowTop, _, arrowBottom) = box(RED)
        val margin = with(compose.density) { PaneMargin.roundToPx() }
        assertEquals("the bar starts the line, at the margin", margin, greenLeft)
        assertEquals("arrow's top, bar's $barTop", barTop.toFloat(), arrowTop.toFloat(), 1f)
        assertEquals("arrow's bottom, bar's $barBottom", barBottom.toFloat(), arrowBottom.toFloat(), 1f)
        assertEquals("arrow's left, bar's right $greenRight", greenRight + 1f, arrowLeft.toFloat(), 1f)
    }

    /** Left, top, right and bottom of the pixels drawn exactly in [color]. */
    private fun box(color: UInt): List<Int> {
        val image = compose.onRoot().captureToImage().toPixelMap()
        val wanted = Color(color.toInt())
        val at =
            (0 until image.width)
                .flatMap { x -> (0 until image.height).map { y -> x to y } }
                .filter { (x, y) -> image[x, y] == wanted }
        return listOf(at.minOf { it.first }, at.minOf { it.second }, at.maxOf { it.first }, at.maxOf { it.second })
    }

    /** The left edge of the cursor's honey block, in pixels. */
    private fun blockLeft(): Int {
        val image = compose.onRoot().captureToImage().toPixelMap()
        return (0 until image.width).first { x -> (0 until image.height).any { y -> image[x, y] == Honey.accent } }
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
        val shown = PaneShown(text, cursor, screenTop = 60)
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
    private fun held(from: Int) = (from until from + 200).joinToString("\n") { "line $it" }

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

/** Cells measured in rows and lines for a cell's size: many, as the pane measures them. */
private const val CELLS = 50

/** CJK chars in a row, two columns each. */
private const val WIDE_CHARS = 10

/** The prompt's colours: a segment, the arrow, the next segment. */
private const val GREEN = 0xFF98C379u
private const val RED = 0xFFE06C75u
private const val BLUE = 0xFF61AFEFu
