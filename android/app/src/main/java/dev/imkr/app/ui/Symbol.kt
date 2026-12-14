package dev.imkr.app.ui

import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp

/** The size of a symbol in a row of the session list: its text's, as one cell is in the sidebar. */
val SYMBOL: TextUnit = 14.sp

/** The size of a symbol beside a menu's entry, where Material puts its 24 dp icons. */
val MENU_SYMBOL: TextUnit = 20.sp

/**
 * One of the sidebar's Nerd Font symbols ([Glyphs]) in [color], the same glyph the
 * sidebar draws: every symbol of a row at one [size], on the text's line.
 */
@Composable
fun Symbol(
    glyph: String,
    color: Color,
    modifier: Modifier = Modifier,
    size: TextUnit = SYMBOL,
) {
    Text(
        glyph,
        color = color,
        fontFamily = SymbolsFont,
        fontSize = size,
        lineHeight = size,
        textAlign = TextAlign.Center,
        maxLines = 1,
        modifier = modifier,
    )
}
