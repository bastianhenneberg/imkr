package dev.imkr.app.ui

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.AgentState

/**
 * Each state as imkr's TUI draws it: the glyph from src/agent.rs
 * (`AgentState::symbol`), the style from src/sidebar.rs (`state_style`), the
 * colours from src/theme.rs (`HONEY`: `warning` and `accent` 250,190,0;
 * `danger` LightRed; `success` LightGreen; `magenta` 198,120,221).
 */
class GlyphsTest {
    /** The spinner's resting frame, the TUI's symbol too (src/agent.rs `AgentState::symbol`): the same on both. */
    @Test
    fun `working is the spinner's first frame in the warning colour`() {
        assertEquals(Look("✢", Color(250, 190, 0), bold = false), Glyphs.look(AgentState.WORKING))
        assertEquals(Glyphs.SPINNER.first(), Glyphs.look(AgentState.WORKING).glyph)
    }

    /** Bug #1804: not done, nothing to do either; the working colour, dim, as the TUI draws it. */
    @Test
    fun `waiting in the background is a plain part circle in the warning colour, dim`() {
        val dim = Color(250, 190, 0).copy(alpha = 0.55f)
        assertEquals(Look("◔", dim, bold = false), Glyphs.look(AgentState.BACKGROUND))
    }

    @Test
    fun `blocked is a bold diamond in the danger colour`() {
        assertEquals(Look("◆", Honey.danger, bold = true), Glyphs.look(AgentState.BLOCKED))
    }

    @Test
    fun `idle is a plain tick in the success colour`() {
        assertEquals(Look("✓", Honey.success, bold = false), Glyphs.look(AgentState.IDLE))
    }

    @Test
    fun `done is a bold star in the success colour`() {
        assertEquals(Look("✦", Honey.success, bold = true), Glyphs.look(AgentState.DONE))
    }

    @Test
    fun `failed is a bold cross in magenta`() {
        assertEquals(Look("✗", Color(198, 120, 221), bold = true), Glyphs.look(AgentState.FAILED))
    }

    /** src/sidebar.rs `dots_in` with a Nerd Font: `md-numeric_N_circle`, idle dim (`muted`). */
    @Test
    fun `dots are numbered circles of the window, idle ones dim`() {
        assertEquals(Look(glyph(0xF0CA0), Honey.danger, bold = true), Glyphs.dot(AgentState.BLOCKED, 1))
        assertEquals(glyph(0xF0CA4), Glyphs.dot(AgentState.WORKING, 3).glyph)
        assertEquals(Look(glyph(0xF0CB0), Honey.muted, bold = false), Glyphs.dot(AgentState.IDLE, 9))
        assertEquals("●12", Glyphs.dot(AgentState.DONE, 12).glyph)
    }

    @Test
    fun `marks are the sidebar's`() {
        assertEquals("◌", Glyphs.DORMANT)
    }

    @Test
    fun `the spinner turns on its own clock`() {
        assertEquals(0, Glyphs.spinnerFrame(0))
        assertEquals(0, Glyphs.spinnerFrame(Glyphs.SPINNER_FRAME_MS - 1))
        assertEquals(1, Glyphs.spinnerFrame(Glyphs.SPINNER_FRAME_MS))
        assertEquals(0, Glyphs.spinnerFrame(Glyphs.SPINNER_FRAME_MS * Glyphs.SPINNER.size))
        // Every frame is a glyph phones draw as text: no emoji-style ✳.
        assertEquals(listOf("✢", "✶", "✻", "✽", "✻", "✶", "✢", "·"), Glyphs.SPINNER)
    }

    @Test
    fun `nerd font icons get the bundled font, the rest stays`() {
        val text = withSymbols("a " + glyph(0xE0A0) + " b " + glyph(0xF0CA0))
        val spans = text.spanStyles.map { text.text.substring(it.start, it.end) to it.item.fontFamily }
        assertEquals(listOf(glyph(0xE0A0) to SymbolsFont, glyph(0xF0CA0) to SymbolsFont), spans)
    }

    @Test
    fun `windows have the TUI's colours`() {
        // The app's own, as in 0.21.188: blue, magenta, cyan, success, orange, accent, round again.
        assertEquals(Color(97, 175, 239), Honey.window(1))
        assertEquals(Color(198, 120, 221), Honey.window(2))
        assertEquals(Color(86, 182, 194), Honey.window(3))
        assertEquals(Color(232, 145, 74), Honey.window(5))
        assertEquals(Honey.accent, Honey.window(6))
        assertEquals(Honey.window(1), Honey.window(7))
    }

    /** The character at [codePoint], as the TUI writes it with `char::from_u32`. */
    private fun glyph(codePoint: Int) = String(Character.toChars(codePoint))
}
