package dev.imkr.app.pane

import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.em
import dev.imkr.app.R
import dev.imkr.app.ui.SymbolsFont

/**
 * A pane's font: Adwaita Mono, bundled (res/font, licence and how it was cut
 * in assets/licenses). A phone's own monospace font lacks the marks agents
 * draw (Claude Code's ✻ ⏵ ⎿, box corners), and the font it falls back to
 * for them has other widths: columns slid. This one has them all, every
 * glyph one cell wide.
 */
val TerminalFont =
    FontFamily(
        Font(R.font.adwaita_mono_regular),
        Font(R.font.adwaita_mono_bold, FontWeight.Bold),
    )

/** A cell's width in [TerminalFont], in font sizes: 600 of its 1000 units. */
const val CELL_EM = 0.6f

/**
 * Nerd Font icons in a pane: a full font size wide in [SymbolsFont], drawn
 * at a cell's width as a terminal fits them, so the columns after them stay.
 */
val PaneIcon = SpanStyle(fontFamily = SymbolsFont, fontSize = CELL_EM.em)
