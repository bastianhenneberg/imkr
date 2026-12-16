package dev.imkr.app.ui

import dev.imkr.app.LookFixture
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.AgentState

/**
 * Each state as imkr's TUI draws it: the glyph from src/agent.rs
 * (`AgentState::symbol`), the style from src/sidebar.rs (`state_style`), the
 * colours from src/theme.rs (`HONEY`: `warning` and `accent` 250,190,0;
 * `danger` LightRed; `success` LightGreen; `magenta` 198,120,221). The values
 * are in mobile/look/look.txt, which the iPhone app's tests check as well.
 */
class GlyphsTest {
    /** The spinner's resting frame, the TUI's symbol too (src/agent.rs `AgentState::symbol`): the same on both. */
    @Test
    fun `working is the spinner's first frame in the warning colour`() {
        assertEquals(LookFixture.states[AgentState.WORKING], Glyphs.look(AgentState.WORKING))
        assertEquals(Glyphs.SPINNER.first(), Glyphs.look(AgentState.WORKING).glyph)
    }

    /** Bug #1804: not done, nothing to do either; the working colour, dim, as the TUI draws it. */
    @Test
    fun `waiting in the background is a plain part circle in the warning colour, dim`() {
        assertEquals(LookFixture.states[AgentState.BACKGROUND], Glyphs.look(AgentState.BACKGROUND))
    }

    @Test
    fun `blocked is a bold diamond in the danger colour`() {
        assertEquals(LookFixture.states[AgentState.BLOCKED], Glyphs.look(AgentState.BLOCKED))
    }

    @Test
    fun `idle is a plain tick in the success colour`() {
        assertEquals(LookFixture.states[AgentState.IDLE], Glyphs.look(AgentState.IDLE))
    }

    @Test
    fun `done is a bold star in the success colour`() {
        assertEquals(LookFixture.states[AgentState.DONE], Glyphs.look(AgentState.DONE))
    }

    @Test
    fun `failed is a bold cross in magenta`() {
        assertEquals(LookFixture.states[AgentState.FAILED], Glyphs.look(AgentState.FAILED))
    }

    /** src/sidebar.rs `dots_in` with a Nerd Font: `md-numeric_N_circle`, idle dim (`muted`). */
    @Test
    fun `dots are numbered circles of the window, idle ones dim`() {
        assertEquals(4, LookFixture.dots.size)
        for ((at, look) in LookFixture.dots) assertEquals("$at", look, Glyphs.dot(at.first, at.second))
    }

    @Test
    fun `marks are the sidebar's`() {
        val marks =
            mapOf(
                "dormant" to Glyphs.DORMANT,
                "open" to Glyphs.OPEN,
                "shut" to Glyphs.SHUT,
                "home" to Glyphs.HOME,
                "away" to Glyphs.AWAY,
                "bee" to Glyphs.BEE,
                "keeper" to Glyphs.KEEPER,
                "session" to Glyphs.SESSION,
                "window" to Glyphs.WINDOW,
                "shell" to Glyphs.SHELL,
                "questions" to Glyphs.QUESTIONS,
                "later" to Glyphs.LATER,
            )
        assertEquals(LookFixture.symbols, marks)
    }

    @Test
    fun `a count of agents is in its state's colour, idle ones grey`() {
        assertEquals(3, LookFixture.tones.size)
        for ((state, colour) in LookFixture.tones) assertEquals("$state", colour, Glyphs.stateColor(state))
    }

    @Test
    fun `the theme's colours are the TUI's`() {
        val honey =
            mapOf(
                "accent" to Honey.accent,
                "accentDim" to Honey.accentDim,
                "onAccent" to Honey.onAccent,
                "danger" to Honey.danger,
                "success" to Honey.success,
                "blue" to Honey.blue,
                "cyan" to Honey.cyan,
                "magenta" to Honey.magenta,
                "orange" to Honey.orange,
                "muted" to Honey.muted,
                "subtle" to Honey.subtle,
                "background" to Honey.background,
                "surface" to Honey.surface,
                "text" to Honey.text,
            )
        assertEquals(LookFixture.colours, honey)
    }

    @Test
    fun `the spinner turns on its own clock`() {
        assertEquals(0, Glyphs.spinnerFrame(0))
        assertEquals(0, Glyphs.spinnerFrame(Glyphs.SPINNER_FRAME_MS - 1))
        assertEquals(1, Glyphs.spinnerFrame(Glyphs.SPINNER_FRAME_MS))
        assertEquals(0, Glyphs.spinnerFrame(Glyphs.SPINNER_FRAME_MS * Glyphs.SPINNER.size))
        // Every frame is a glyph phones draw as text: no emoji-style ✳.
        assertEquals(LookFixture.spinner, Glyphs.SPINNER)
        assertEquals(LookFixture.spinnerMs, Glyphs.SPINNER_FRAME_MS)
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
        assertEquals(7, LookFixture.windows.size)
        for ((n, colour) in LookFixture.windows) assertEquals("window $n", colour, Honey.window(n))
    }

    /** The character at [codePoint], as the TUI writes it with `char::from_u32`. */
    private fun glyph(codePoint: Int) = String(Character.toChars(codePoint))
}
