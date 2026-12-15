package dev.imkr.app.pane

import android.graphics.Typeface
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.font.createFontFamilyResolver
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.sp
import dev.imkr.app.ui.SymbolsFont
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.PaneSpan

/**
 * Every char of a pane stands in the column the terminal gives it, measured
 * with the real fonts (native graphics): after Nerd Font icons, emoji, an
 * emoji the terminal counts as one column (U+FE0F), CJK, and a char no
 * bundled font has.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PaneColumnsTest {
    /** Laid out at [size] sp on a screen of [density]: its cell's width, and [columns] for it. */
    private class Screen(
        density: Float,
        size: Float,
    ) {
        val fonts = createFontFamilyResolver(RuntimeEnvironment.getApplication())
        val measurer =
            TextMeasurer(
                fonts,
                Density(density),
                LayoutDirection.Ltr,
            )
        val style = STYLE.copy(fontSize = size.sp)
        val cell = measurer.measure("M".repeat(COUNT), style, softWrap = false).getLineRight(0) / COUNT
        val columns =
            PaneColumns(
                measurer,
                style,
                Size(cell, cell),
                PaneSeparators(fonts.resolve(SymbolsFont).value as Typeface),
            )
    }

    private fun `every char stands at its column times the cell width`(screen: Screen) {
        val pane = screen.columns.layout(TEXT, emptyList(), CELLS)
        val digits = TEXT.indices.filter { TEXT[it].isDigit() }
        val stand = digits.map { pane.text.getHorizontalPosition(pane.laidOut(it), usePrimaryDirection = true) }
        val columns = listOf(0, 2, 4, 7, 10, 12, 14, 16, 18)
        for ((x, column) in stand.zip(columns)) {
            assertEquals("$stand, cell ${screen.cell}", column * screen.cell, x, HALF_PIXEL)
        }
        assertEquals(List(pane.places.size) { 1 }, pane.places.map { it.line })
    }

    @Test
    fun `every char stands at its column, cells of whole pixels`() {
        val screen = Screen(density = 1f, size = 100f)
        `every char stands at its column times the cell width`(screen)
        // Drawn over the blanks: the Powerline cap, the clouds, the globe, the CJK char, the helm wheel.
        assertEquals(
            listOf(1 to 1, 3 to 1, 5 to 2, 8 to 2, 11 to 1, 15 to 1, 17 to 1),
            screen.columns
                .layout(TEXT, emptyList(), CELLS)
                .places
                .map { it.column to it.columns },
        )
    }

    /** Robolectric rounds each glyph to pixels here, an icon one narrower than a letter: icons are places too. */
    @Test
    fun `every char stands at its column, cells of a phone's size`() =
        `every char stands at its column times the cell width`(Screen(density = PHONE, size = 12f))

    @Test
    fun `a glyph and the text after it keep their looks`() {
        val red = 0xFFE06C75u
        val blue = 0xFF61AFEFu
        // The prompt's segment: the cloud and the "2" after it, red on blue.
        val span = PaneSpan(LINE + 3u, LINE + 6u, red, blue, bold = true, italic = false, underline = false)
        val pane = Screen(density = 1f, size = 100f).columns.layout(TEXT, listOf(span), CELLS)
        val laidOut = pane.text.layoutInput.text
        val looks = laidOut.spanStyles.single { it.item.color == Color(red.toInt()) }
        // The cloud is one blank, then the "2": its background behind both.
        assertEquals(" 2", laidOut.text.substring(looks.start, looks.end))
        assertEquals(Color(blue.toInt()), looks.item.background)
        // After the Powerline cap, a place of its own.
        val cloud =
            pane.places[1]
                .glyph!!
                .layoutInput.text
        assertEquals("\u2601\uFE0F", cloud.text)
        val drawn = cloud.spanStyles.single().item
        assertEquals(Color(red.toInt()), drawn.color)
        // Its background is the blank's under it, as tall as the line.
        assertEquals(Color.Unspecified, drawn.background)
    }

    @Test
    fun `a text of letters and icons alone is laid out as it is`() {
        // Powerline's branch is an icon, not a separator.
        val text = "\uE0A0 ok \u276F \uDB81\uDFB7 \u2500"
        val pane = Screen(density = 1f, size = 100f).columns.layout(text, emptyList(), emptyList())
        assertEquals(emptyList<Place>(), pane.places)
        assertEquals(text, pane.text.layoutInput.text.text)
    }

    private companion object {
        const val COUNT = 50

        /** A phone's pixels per dp, 420 dpi. */
        const val PHONE = 2.625f

        const val HALF_PIXEL = 0.5f

        /** Where the line under test starts: after "x\n". */
        const val LINE = 2u

        /**
         * The line under test in the middle, as the machine sends it: digits between a Powerline cap, a cloud
         * with U+FE0F (one column), a globe and a CJK char (two each), the helm wheel no bundled font has, a
         * Nerd Font icon, two more clouds.
         */
        val TEXT =
            listOf(
                "x",
                "0\uE0B61\u2601\uFE0F2\uD83C\uDF103\u4E2D4\u26385\uDB81\uDFB76\u2601\uFE0F7\u2601\uFE0F8",
                "ab",
                "y",
            ).joinToString("\n")

        /** The cells of [TEXT] the machine counts other than one char one column (mobile/core). */
        val CELLS =
            listOf(3 to 5, 6 to 8, 9 to 10, 16 to 18, 19 to 21)
                .zip(listOf(1u, 2u, 2u, 1u, 1u))
                .map { (range, columns) ->
                    PaneCells(LINE + range.first.toUInt(), LINE + range.second.toUInt(), columns)
                }
    }

    /**
     * A finger among the blanks a wide char is laid out as takes the edge of
     * the char nearer to it: marked text never holds half a char.
     */
    @Test
    fun `an offset among a wide char's blanks is the char's nearer edge`() {
        val screen = Screen(density = 1f, size = 100f)
        val text = "a\u4E2Db\uD83C\uDF0Dc"
        val cells = listOf(PaneCells(1u, 2u, 2u), PaneCells(3u, 5u, 2u))
        val pane = screen.columns.layout(text, emptyList(), cells)
        // Laid out: a, two blanks, b, two blanks, c.
        assertEquals(listOf(0, 1, 2, 2, 3, 5, 5, 6), (0..7).map { pane.inText(it) })
        // And back: every offset in the text where it is laid out.
        assertEquals(listOf(0, 1, 3, 4, 4, 6, 7), (0..6).map { pane.laidOut(it) })
    }
}
