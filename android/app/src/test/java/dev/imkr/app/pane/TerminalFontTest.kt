package dev.imkr.app.pane

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.createFontFamilyResolver
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.sp
import dev.imkr.app.ui.withSymbols
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode

/**
 * A pane's columns stay where the terminal put them: every mark agents draw
 * is as wide as a letter. Measured with the real font (native graphics).
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class TerminalFontTest {
    private val measurer =
        TextMeasurer(createFontFamilyResolver(RuntimeEnvironment.getApplication()), Density(1f), LayoutDirection.Ltr)
    private val style = TextStyle(fontFamily = TerminalFont, fontSize = SIZE.sp)

    private fun width(
        text: AnnotatedString,
        bold: Boolean = false,
    ): Int {
        val weighted = style.copy(fontWeight = if (bold) FontWeight.Bold else null)
        return measurer.measure(text, weighted, softWrap = false).size.width
    }

    private fun width(
        text: String,
        bold: Boolean = false,
    ) = width(AnnotatedString(text), bold)

    @Test
    fun `a cell is the width the pane counts with`() {
        assertEquals(CELL_EM * SIZE * COUNT, width("M".repeat(COUNT)).toFloat(), 1f)
    }

    @Test
    fun `claude code's marks and box rules are one cell each, plain and bold`() {
        val cell = width("M".repeat(COUNT))
        val wrong =
            MARKS.filter { mark ->
                listOf(false, true).any { bold -> width(mark.toString().repeat(COUNT), bold) != cell }
            }
        assertEquals("not one cell wide", "", wrong)
    }

    @Test
    fun `a nerd font icon takes one cell`() {
        val cell = width("M".repeat(COUNT))
        // nf-fa-home, nf-dev-git_branch, nf-md-numeric_1_circle
        for (icon in listOf("", "", String(Character.toChars(0xF0CA0)))) {
            assertEquals(icon, cell.toFloat(), width(withSymbols(icon.repeat(COUNT), PaneIcon)).toFloat(), 1f)
        }
    }

    private companion object {
        const val SIZE = 100f
        const val COUNT = 10

        /**
         * What Claude Code and the shells around it draw (read from its screen):
         * the spinner, ⏵⏵ before "bypass permissions on", ⎿ under a tool call,
         * the box around the input, and the marks of its lists and answers.
         */
        const val MARKS = "·✢✳✶✻✽⏵⎿⏺●❯…╭╮╰╯─│├└┌┐┘┬┴┼═║✓✔✗✘⚠↓↑→←⇣⇡↯⧉◯▐▛█▜▌▝▘■□▪☐☒※∴≈×▶▸►◆◇○◉★☆•⏎⌘"
    }
}
