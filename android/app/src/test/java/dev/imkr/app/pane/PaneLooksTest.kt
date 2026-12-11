package dev.imkr.app.pane

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.PaneSpan

class PaneLooksTest {
    /** A plain stretch: each test sets what it needs with `copy`. */
    private fun span(
        start: Int,
        end: Int,
    ) = PaneSpan(start.toUInt(), end.toUInt(), null, null, bold = false, italic = false, underline = false)

    /** Claude Code's orange (215,119,87) in bold, a grey background, italic and underlined. */
    @Test
    fun `spans become the text's looks`() {
        val text =
            paneText(
                "● Done\n> tip",
                listOf(
                    span(0, 1).copy(color = 0xFFD77757u, bold = true),
                    span(2, 6).copy(background = 0xFF3E4451u),
                    span(9, 12).copy(italic = true, underline = true),
                ),
            )
        assertEquals("● Done\n> tip", text.text)
        val looks = text.spanStyles.associate { it.start to Triple(it.end, it.item.color, it.item.background) }
        assertEquals(Triple(1, Color(0xFFD77757), Color.Unspecified), looks[0])
        assertEquals(Triple(6, Color.Unspecified, Color(0xFF3E4451)), looks[2])
        assertEquals(
            FontWeight.Bold,
            text.spanStyles
                .single { it.start == 0 }
                .item.fontWeight,
        )
        val tip = text.spanStyles.single { it.start == 9 }.item
        assertEquals(FontStyle.Italic, tip.fontStyle)
        assertEquals(TextDecoration.Underline, tip.textDecoration)
    }

    /** The view drops the empty rows at the end: spans there are cut or left out. */
    @Test
    fun `spans past the text are cut to it`() {
        val text = paneText("ab", listOf(span(1, 9).copy(color = 0xFFE06C75u), span(5, 6).copy(color = 0xFFE06C75u)))
        assertEquals(listOf(1 to 2), text.spanStyles.map { it.start to it.end })
    }

    @Test
    fun `nerd font icons keep their font beside the looks`() {
        val text = paneText(" x", listOf(span(2, 3).copy(color = 0xFF98C379u)))
        assertEquals(PaneIcon, text.spanStyles.single { it.start == 0 }.item)
    }
}
