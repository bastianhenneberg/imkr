package dev.imkr.app.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import dev.imkr.app.R
import uniffi.imkr_mobile.AgentState

/**
 * How imkr's TUI marks things, in one place: the glyphs and colours of its
 * sidebar, read from its code (each names where), in the colours of [Honey].
 */
object Glyphs {
    /** A session that is stopped or closed (src/sidebar.rs, the session's marker). */
    const val DORMANT = "◌"

    /** A group that is open or shut, as the sidebar's file tree shows a directory. */
    const val OPEN = "▾"
    const val SHUT = "▸"

    /**
     * A bee, Nerd Fonts' `md-bee` as the sidebar draws it with `nerd_font`
     * (src/sidebar.rs `Icons::bee`): before a session a keeper started, and
     * with a number after a row's dots for the sessions under it. Drawn in
     * [SymbolsFont].
     */
    val BEE = String(Character.toChars(0xF0FA1))

    /**
     * The sidebar's other symbols with `nerd_font` (src/sidebar.rs `Icons`), the
     * same code points, so both draw the same: a keeper's session
     * (`md-hexagon_multiple_outline`), a session of its own (`md-console`), a
     * window (`md-application_outline`), a shell (`md-console_line`), open
     * questions (`md-comment_question`), marked for later (`md-clock_outline`).
     * Drawn in [SymbolsFont].
     */
    val KEEPER = String(Character.toChars(0xF10F2))
    val SESSION = String(Character.toChars(0xF018D))
    val WINDOW = String(Character.toChars(0xF0614))
    val SHELL = String(Character.toChars(0xF07B7))
    val QUESTIONS = String(Character.toChars(0xF0817))
    val LATER = String(Character.toChars(0xF0150))

    /** The machine this phone is paired with, and those it reaches (`App::machine_label`). */
    const val HOME = "⌂"
    const val AWAY = "⇄"

    /**
     * A working agent's mark, animated: the glyphs Claude Code's spinner draws,
     * which imkr reads to tell an agent works (src/pane.rs `starts_status`),
     * there and back, starting on one that shows when it stands still. The
     * TUI's sidebar shows a still ● (`AgentState::symbol`). `✳` and `✺` are
     * left out: phones draw `✳` as an emoji.
     */
    val SPINNER = listOf("✢", "✶", "✻", "✽", "✻", "✶", "✢", "·")

    /** How long a spinner frame shows. */
    const val SPINNER_FRAME_MS = 120L

    /** The spinner frame at [elapsedMs] since it started. */
    fun spinnerFrame(elapsedMs: Long): Int = ((elapsedMs / SPINNER_FRAME_MS) % SPINNER.size).toInt()

    /** The glyph of [state] (src/agent.rs `AgentState::symbol`) and its style (src/sidebar.rs `state_style`). */
    fun look(state: AgentState): Look =
        when (state) {
            AgentState.WORKING -> Look(SPINNER.first(), Honey.accent, bold = false)
            AgentState.BACKGROUND -> Look("◔", Honey.accentDim, bold = false)
            AgentState.BLOCKED -> Look("◆", Honey.danger, bold = true)
            AgentState.IDLE -> Look("✓", Honey.success, bold = false)
            AgentState.DONE -> Look("✦", Honey.success, bold = true)
            AgentState.FAILED -> Look("✗", Honey.magenta, bold = true)
        }

    /**
     * The colour of [state] where it marks more than one agent — the bee for
     * the sessions under a row, a tree line — idle ones grey as their dots are
     * (src/sidebar.rs `hive_style`).
     */
    fun stateColor(state: AgentState): Color = if (state == AgentState.IDLE) Honey.muted else look(state).color

    /**
     * An agent's dot after its session's name (src/sidebar.rs `dots_in`, with a
     * Nerd Font as the app bundles one): its window's number in a circle, in its
     * state's style; idle ones dim.
     */
    fun dot(
        state: AgentState,
        window: Int,
    ): Look {
        val glyph =
            if (window in 1..MAX_CIRCLED) {
                // `md-numeric_N_circle`, each followed by its outline, hence two apart.
                String(Character.toChars(NUMERIC_CIRCLE + 2 * (window - 1)))
            } else {
                "●$window"
            }
        val style = if (state == AgentState.IDLE) Look(glyph, Honey.muted, bold = false) else look(state)
        return style.copy(glyph = glyph)
    }

    private const val NUMERIC_CIRCLE = 0xF0CA0
    private const val MAX_CIRCLED = 9
}

/** A glyph and how it is drawn. */
data class Look(
    val glyph: String,
    val color: Color,
    val bold: Boolean,
) {
    val style: SpanStyle get() = SpanStyle(color = color, fontWeight = if (bold) FontWeight.Bold else null)
}

/** Nerd Fonts' symbols, bundled: phones have no font with them (res/font, licence in assets/licenses). */
val SymbolsFont = FontFamily(Font(R.font.symbols_nerd_font_mono))

/** Nerd Font icons as they are drawn in running text. */
private val ICON = SpanStyle(fontFamily = SymbolsFont)

/** Whether [codePoint] is in a private use area, where Nerd Fonts put their icons. */
private fun privateUse(codePoint: Int): Boolean = PRIVATE_USE.any { codePoint in it }

/** Unicode's private use areas: the basic one and planes 15 and 16. */
private val PRIVATE_USE = listOf(0xE000..0xF8FF, 0xF0000..0xFFFFD, 0x100000..0x10FFFD)

/**
 * [text] with its Nerd Font icons drawn in [SymbolsFont]: no other font a phone has knows them.
 * [icon] is how they are drawn, [SymbolsFont] at least.
 */
fun withSymbols(
    text: String,
    icon: SpanStyle = ICON,
): AnnotatedString =
    buildAnnotatedString {
        appendWithSymbols(text, icon)
    }

/** Appends [text], its Nerd Font icons in [icon]. */
fun AnnotatedString.Builder.appendWithSymbols(
    text: String,
    icon: SpanStyle = ICON,
) {
    // In runs: a pane's text is long, and has few icons.
    var at = 0
    while (at < text.length) {
        val inIcon = privateUse(text.codePointAt(at))
        var end = at
        while (end < text.length && privateUse(text.codePointAt(end)) == inIcon) {
            end += Character.charCount(text.codePointAt(end))
        }
        if (inIcon) {
            withStyle(icon) { append(text, at, end) }
        } else {
            append(text, at, end)
        }
        at = end
    }
}
