package dev.imkr.app.pane

import androidx.compose.runtime.Immutable
import androidx.compose.ui.text.AnnotatedString
import uniffi.imkr_mobile.PaneCursor

/**
 * A pane's text as the terminal shows it ([paneText]: in its colours), where the program's cursor is in it,
 * and the line its screen begins at ([screenTop]), the history above; `null` when the machine is too old to say.
 */
@Immutable
data class PaneShown(
    val text: AnnotatedString,
    val cursor: PaneCursor? = null,
    val screenTop: Int? = null,
)

/** The pane's [text] in its looks ([PaneUiState.spans]), with its cursor and the line its screen begins at. */
fun PaneUiState.shown(text: String) = PaneShown(paneText(text, spans), cursor, screenTop)

/**
 * [text] with blank lines below so that from its screen's top line ([screenTop]) on it holds [rows] lines, the
 * rows of the phone's screen: drawn from the last line up, that line is at the top, as in a terminal. After
 * Ctrl-L the screen is the prompt alone and the old screen history; unpadded, the old text stood right above
 * the prompt. Unchanged where the screen already fills them, or the machine did not say where it begins.
 */
fun PaneShown.onScreen(rows: Int): AnnotatedString {
    val top = screenTop ?: return text
    val missing = top + rows - (text.count { it == '\n' } + 1)
    return if (missing <= 0) text else text + AnnotatedString("\n".repeat(missing))
}
