package dev.imkr.app.pane

import androidx.compose.runtime.Immutable
import androidx.compose.ui.text.AnnotatedString
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneSpan

/** A pane's text as the terminal shows it ([paneText]: in its colours), and where the program's cursor is in it. */
@Immutable
data class PaneShown(
    val text: AnnotatedString,
    val cursor: PaneCursor? = null,
)

/** The pane's [text] in its looks ([spans]), with its [cursor]. */
fun paneShown(
    text: String,
    spans: List<PaneSpan>,
    cursor: PaneCursor?,
) = PaneShown(paneText(text, spans), cursor)
