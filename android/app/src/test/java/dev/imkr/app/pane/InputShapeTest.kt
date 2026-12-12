package dev.imkr.app.pane

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.unit.dp
import dev.imkr.app.ui.ImkrTheme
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
 * The controls in the input's bottom corners keep their distance to its edge
 * however many lines the text has: beside, below and diagonally out of the
 * corner, the pixels next to the keyboard symbol and the send circle are the
 * field's own colour, not its outline nor what lies outside it.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w412dp-h915dp-xxhdpi")
class InputShapeTest {
    @get:Rule val compose = createComposeRule()

    private val actions =
        object : PaneActions {
            override fun send(enter: Boolean) = Unit

            override fun key(key: PaneKey) = Unit

            override fun direct(typed: List<Typed>) = Unit

            override fun back() = Unit

            override fun fit(fit: PaneFit) = Unit

            override fun phoneSize(on: Boolean) = Unit

            override fun showLayout(on: Boolean) = Unit

            override fun switchTo(pane: Pane) = Unit

            override fun notes() = Unit

            override fun dictate(step: DictateStep) = Unit
        }

    private val offered = DictationUi(offered = true, limitSeconds = 120)

    /** The input with [draft], 412 dp wide like the phone; checks both bottom corners. */
    private fun assertCornersClear(
        draft: String,
        dictation: DictationUi = offered,
    ) {
        var field = Color.Unspecified
        compose.setContent {
            ImkrTheme {
                field = MaterialTheme.colorScheme.surfaceContainerHigh
                Box(Modifier.width(412.dp)) { Input(TextFieldState(draft), false, dictation, actions) }
            }
        }
        val input = compose.onNodeWithTag(INPUT_TAG)
        val origin = input.fetchSemanticsNode().boundsInRoot.topLeft
        val pixels = input.captureToImage().toPixelMap()
        val density = compose.density.density
        val radius = CONTROL.value / 2 * density
        val corners =
            listOf(
                "Type straight into the pane" to -1f,
                "Send" to 1f,
            )
        for ((control, side) in corners) {
            val centre =
                compose
                    .onNodeWithContentDescription(control)
                    .fetchSemanticsNode()
                    .boundsInRoot.center - origin
            // Out of the corner: sideways, down, and on the diagonal between them.
            val ways = listOf(Offset(side, 0f), Offset(0f, 1f), Offset(side, 1f) / sqrt(2f))
            for (way in ways) {
                for (step in 1..STEPS) {
                    val at = centre + way * (radius + step * STEP_DP * density)
                    val seen = pixels[at.x.toInt(), at.y.toInt()]
                    assertTrue(
                        "'$draft': ${STEP_DP * step} dp past '$control' towards $way is $seen, " +
                            "not the field's $field",
                        seen.near(field),
                    )
                }
            }
        }
    }

    private fun Color.near(other: Color) =
        abs(red - other.red) < TOLERANCE && abs(green - other.green) < TOLERANCE && abs(blue - other.blue) < TOLERANCE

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

    private companion object {
        /** Wraps once in the 412 dp wide input. */
        const val TWO_LINES = "echo the keeper should rebase the pane now"

        /** Checked every half dp up to 2.5 dp: the padding is 4 dp, the outline takes the outer one. */
        const val STEP_DP = 0.5f
        const val STEPS = 5

        /** Colour channels may differ this much from the field's: none of the outline's antialiasing. */
        const val TOLERANCE = 0.03f
    }
}
