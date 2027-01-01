package dev.imkr.app.pane

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.unit.dp
import dev.imkr.app.ui.ImkrTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import kotlin.math.abs
import kotlin.math.sqrt

/**
 * Where the input's controls sit as its text grows. In its bottom corners the
 * keyboard symbol and the send circle keep their distance to the edge: beside,
 * below and diagonally out of the corner, the pixels next to them are the
 * field's own colour, not its outline nor what lies outside it. And they stay
 * at the bottom, centred on the last line, without moving as lines come.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w412dp-h915dp-xxhdpi")
class InputShapeTest {
    @get:Rule val compose = createAndroidComposeRule<ComponentActivity>()

    private val actions =
        object : PaneActions {
            override fun answers() = Unit

            override fun change(change: PaneChange) = Unit

            override fun send(enter: Boolean) = Unit

            override fun key(key: PaneKey) = Unit

            override fun direct(typed: List<Typed>) = Unit

            override fun back() = Unit

            override fun fit(fit: PaneFit) = Unit

            override fun wheel(lines: Int) = Unit

            override fun toEnd() = Unit

            override fun phoneSize(on: Boolean) = Unit

            override fun talk(on: Boolean) = Unit

            override fun showLayout(on: Boolean) = Unit

            override fun switchTo(pane: Pane) = Unit

            override fun notes() = Unit

            override fun nextWaiting() = Unit

            override fun dictate(step: DictateStep) = Unit
        }

    private val offered = DictationUi(offered = true, limitSeconds = 120)

    private val draft = TextFieldState()

    private val density get() = compose.density.density

    /** The input, 412 dp wide like the phone, with [draft] in it and dictation as [dictation] says. */
    private fun show(dictation: DictationUi): Color {
        var field = Color.Unspecified
        compose.setContent {
            ImkrTheme {
                field = MaterialTheme.colorScheme.surfaceContainerHigh
                Box(Modifier.width(412.dp)) { Input(draft, PaneUiState(dictation = dictation), actions) }
            }
        }
        compose.waitForIdle()
        return field
    }

    private fun type(text: String) {
        compose.runOnIdle { draft.edit { replace(0, length, text) } }
        compose.waitForIdle()
    }

    private fun boundsOf(control: String) =
        compose
            .onNodeWithContentDescription(control)
            .fetchSemanticsNode()
            .boundsInWindow

    /**
     * The window as drawn, the way Roborazzi draws it (PixelCopy, behind
     * captureToImage, came back blank now and then in the full suite).
     */
    private fun drawn(): Bitmap {
        val view = compose.activity.window.decorView
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        compose.runOnUiThread { view.draw(Canvas(bitmap)) }
        return bitmap
    }

    private fun Bitmap.at(point: Offset) = Color(getPixel(point.x.toInt(), point.y.toInt()))

    /** With [text] in the input: both bottom corners are clear around their controls. */
    private fun assertCornersClear(
        text: String,
        dictation: DictationUi = offered,
    ) {
        val field = show(dictation)
        type(text)
        val pixels = drawn()
        val radius = CONTROL.value / 2 * density
        for ((control, side) in listOf("Type straight into the pane" to -1f, "Send" to 1f)) {
            val centre = boundsOf(control).center
            // Out of the corner: sideways, down, and on the diagonal between them.
            val ways = listOf(Offset(side, 0f), Offset(0f, 1f), Offset(side, 1f) / sqrt(2f))
            for (way in ways) {
                for (step in 1..STEPS) {
                    val seen = pixels.at(centre + way * (radius + step * STEP_DP * density))
                    assertTrue(
                        "'$text': ${STEP_DP * step} dp past '$control' towards $way is $seen, not the field's $field",
                        seen.near(field),
                    )
                }
            }
        }
    }

    /** With [text] in the input and dictation as [dictation] says: the red circle keeps a gap to the send circle. */
    private fun assertStopClearOfSend(
        text: String,
        dictation: DictationUi,
    ) {
        val field = show(dictation)
        type(text)
        val stop = compose.onNodeWithTag(DICTATE_TAG).fetchSemanticsNode().boundsInWindow
        val send = boundsOf("Send")
        val gap = (send.left - stop.right) / density
        assertEquals("'$text': between the red circle and the send circle", GAP_DP, gap, HALF_DP)
        val pixels = drawn()
        // The middle of the gap, on the circles' common centre line.
        for (step in 2..GAP_STEPS) {
            val seen = pixels.at(Offset(stop.right + step * STEP_DP * density, send.center.y))
            val after = STEP_DP * step
            assertTrue("'$text': $after dp after the red circle is $seen, not the field's $field", seen.near(field))
        }
    }

    private fun Color.near(other: Color) =
        abs(red - other.red) < TOLERANCE && abs(green - other.green) < TOLERANCE && abs(blue - other.blue) < TOLERANCE

    /** Where things sit with [lines] lines of "echo": see [Places]. */
    private fun placesWith(lines: Int): Places {
        type(List(lines) { "echo" }.joinToString("\n"))
        val field = compose.onNodeWithTag(INPUT_TAG).fetchSemanticsNode().boundsInWindow
        val send = boundsOf("Send")
        val pixels = drawn()
        // The text's ink: light pixels in a strip just after the keyboard symbol.
        val from = boundsOf("Type straight into the pane").right + INK_GAP * density
        val strip = (from.toInt() until (from + INK_WIDTH * density).toInt())
        val inked =
            (field.top.toInt() until field.bottom.toInt()).filter { y ->
                strip.any { pixels.at(Offset(it.toFloat(), y.toFloat())).red > INK }
            }
        val lastLine = inked.filter { it > inked.last() - LINE_DP * density }
        val ink = (lastLine.first() + lastLine.last()) / 2f
        return Places(field, send, ink, density)
    }

    /**
     * The send circle's distance to the field's bottom edge and its left
     * side, and the last line's ink against the circle's centre, in dp.
     */
    private data class Places(
        val belowSend: Float,
        val sendLeft: Float,
        val lastLine: Float,
    ) {
        constructor(field: Rect, send: Rect, ink: Float, density: Float) : this(
            (field.bottom - send.bottom) / density,
            (send.left - field.left) / density,
            (ink - send.center.y) / density,
        )
    }

    @Test
    fun `one line, the controls sit clear of the edge`() = assertCornersClear("git status")

    @Test
    fun `two lines, the controls stay clear of the corners`() = assertCornersClear(TWO_LINES)

    @Test
    fun `at its highest, scrolling inside, the controls stay clear of the corners`() =
        assertCornersClear(List(12) { "echo line $it of a long draft" }.joinToString("\n"))

    @Test
    fun `locked dictation over two lines keeps the controls clear of the corners`() =
        assertCornersClear(
            "Der Keeper soll die Pane rebasen.",
            offered.copy(phase = DictationPhase.Recording, locked = true, seconds = 12),
        )

    @Test
    fun `locked, the stop circle does not touch the send circle`() =
        assertStopClearOfSend("git status", offered.copy(phase = DictationPhase.Recording, locked = true, seconds = 12))

    @Test
    fun `locked over two lines, the stop circle does not touch the send circle`() =
        assertStopClearOfSend(TWO_LINES, offered.copy(phase = DictationPhase.Recording, locked = true, seconds = 12))

    @Test
    fun `held, the red microphone does not touch the send circle`() =
        assertStopClearOfSend("git status", offered.copy(phase = DictationPhase.Recording, seconds = 3))

    @Test
    fun `as the text grows the controls stay at the bottom, beside the last line, and nothing jumps`() {
        show(DictationUi())
        val one = placesWith(1)
        for (lines in listOf(2, 3, INPUT_LINES, 12)) {
            val now = placesWith(lines)
            assertEquals("$lines lines: send circle to the bottom edge", one.belowSend, now.belowSend, HALF_DP)
            assertEquals("$lines lines: send circle's left side", one.sendLeft, now.sendLeft, HALF_DP)
            assertEquals("$lines lines: last line to the send circle's centre", one.lastLine, now.lastLine, HALF_DP)
        }
    }

    private companion object {
        const val HALF_DP = 0.5f

        /** Between the controls, as between the text and them: the field's 4 dp. */
        const val GAP_DP = 4f

        /** The gap's inside, every half dp from 1 to 3 dp: clear of both circles' antialiasing. */
        const val GAP_STEPS = 6

        /** The ink of the text: light pixels, from this far after the keyboard symbol, over this width (dp). */
        const val INK = 0.6f
        const val INK_GAP = 8f
        const val INK_WIDTH = 30f

        /** Ink within this many dp above the lowest inked row belongs to the last line (a line is 20 dp). */
        const val LINE_DP = 16f

        /** Wraps once in the 412 dp wide input. */
        const val TWO_LINES = "echo the keeper should rebase the pane now"

        /** Checked every half dp up to 2.5 dp: the padding is 4 dp, the outline takes the outer one. */
        const val STEP_DP = 0.5f
        const val STEPS = 5

        /** Colour channels may differ this much from the field's: none of the outline's antialiasing. */
        const val TOLERANCE = 0.03f
    }
}
