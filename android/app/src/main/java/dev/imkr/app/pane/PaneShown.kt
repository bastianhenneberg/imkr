package dev.imkr.app.pane

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneLink
import uniffi.imkr_mobile.PaneSpan

/**
 * A pane's text as the terminal shows it, in its looks ([spans], drawn as [paneText] does), where the
 * program's cursor is in it, and the line its screen begins at ([screenTop]), the history above; `null` when
 * the machine is too old to say. [cells] are its cells that are not one char one column, drawn into their
 * columns ([PaneColumns]); [links] its links, a tap on one offers to open or copy it ([PaneLinks]).
 */
@Immutable
data class PaneShown(
    val text: String,
    val cursor: PaneCursor? = null,
    val screenTop: Int? = null,
    val spans: List<PaneSpan> = emptyList(),
    val cells: List<PaneCells> = emptyList(),
    val links: List<PaneLink> = emptyList(),
)

/**
 * The pane's [text] with its looks, cursor, the line its screen begins at, its cells that are not one char
 * one column and its links, those past the text (its blank end cut) left out.
 */
fun PaneUiState.shown(text: String): PaneShown {
    val inText = cells.filter { it.end.toInt() <= text.length }
    val linksInText = links.filter { it.end.toInt() <= text.length }
    return PaneShown(text, cursor, screenTop, spans, inText, linksInText)
}

/** [shown], made again only when what it is made of changes. */
@Composable
fun PaneUiState.rememberShown(text: String) = remember(text, spans, cursor, screenTop, cells, links) { shown(text) }

/**
 * [text] with blank lines below so that from its screen's top line ([screenTop]) on it holds [rows] lines, the
 * rows of the phone's screen: drawn from the last line up, that line is at the top, as in a terminal. After
 * Ctrl-L the screen is the prompt alone and the old screen history; unpadded, the old text stood right above
 * the prompt. Unchanged where the screen already fills them, or the machine did not say where it begins.
 */
fun PaneShown.onScreen(rows: Int): String {
    val top = screenTop ?: return text
    val missing = top + rows - (text.count { it == '\n' } + 1)
    return if (missing <= 0) text else text + "\n".repeat(missing)
}
