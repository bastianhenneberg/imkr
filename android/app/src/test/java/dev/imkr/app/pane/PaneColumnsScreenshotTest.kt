package dev.imkr.app.pane

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import dev.imkr.app.ui.ImkrTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneSpan

/**
 * A starship prompt between two rulers (#1832), compared with its PNG in
 * src/test/screenshots as [dev.imkr.app.ScreenshotTest] does: Powerline caps
 * and Nerd Font icons, a cloud with U+FE0F the terminal counts as one column,
 * the helm wheel no bundled font has, a crab two columns wide. Every char
 * stands in its column: the rulers' digits line up with the prompt's.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PaneColumnsScreenshotTest {
    @get:Rule val compose = createComposeRule()

    @Test
    fun `a prompt with icons and emoji stands in its columns`() {
        val ruler = (0 until RULER).joinToString("") { (it % 10).toString() }
        val text = listOf(ruler, PROMPT, ruler, "\u276F ").joinToString("\n")
        val line = ruler.length + 1

        fun at(
            from: Int,
            to: Int,
        ) = (line + from).toUInt() to (line + to).toUInt()

        fun segment(
            from: String,
            to: String,
            background: UInt,
        ): PaneSpan {
            val (start, end) = at(PROMPT.indexOf(from), PROMPT.indexOf(to))
            return PaneSpan(start, end, DARK, background, bold = true, italic = false, underline = false)
        }
        val spans =
            listOf(
                segment("\uF303", "\uE0B0 \u2601", 0xFFE5C07Bu),
                segment(" \u2601", "\uE0B0 \u2638", 0xFF61AFEFu),
                segment(" \u2638", "\uE0B0 \uD83E", 0xFF98C379u),
                segment(" \uD83E", "\uE0B4", 0xFFC678DDu),
            )
        val cloud = PROMPT.indexOf('\u2601')
        val crab = PROMPT.indexOf('\uD83E')
        val cells =
            listOf(at(cloud, cloud + 2) to 1u, at(crab, crab + 2) to 2u).map { (range, columns) ->
                PaneCells(range.first, range.second, columns)
            }
        val shown = PaneShown(text, PaneCursor(text.length.toUInt(), 0u), spans = spans, cells = cells)
        compose.setContent {
            ImkrTheme {
                Surface {
                    PaneText(shown, rememberPaneView(), {}, {}, Modifier.fillMaxSize())
                }
            }
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_prompt_columns.png")
    }

    private companion object {
        const val RULER = 50

        /** The segments' text: the app's dark background. */
        const val DARK = 0xFF1E2127u

        const val PROMPT =
            "\uE0B6\uF303 bastian \uE0B0 \u2601\uFE0F aws \uE0B0 \u2638 k8s \uE0B0 \uD83E\uDD80 1.83 \uE0B4 x"
    }
}
