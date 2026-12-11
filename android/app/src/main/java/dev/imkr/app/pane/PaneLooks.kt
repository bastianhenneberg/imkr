package dev.imkr.app.pane

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import dev.imkr.app.ui.appendWithSymbols
import uniffi.imkr_mobile.PaneSpan

/**
 * [text] as a pane draws it: Nerd Font icons at a cell's width ([PaneIcon]),
 * the stretches the core resolved ([spans]: ARGB colours already readable on
 * the app's background) in their looks. Spans past the text are cut to it.
 */
fun paneText(
    text: String,
    spans: List<PaneSpan>,
): AnnotatedString =
    buildAnnotatedString {
        appendWithSymbols(text, PaneIcon)
        for (span in spans) {
            val start = span.start.toInt()
            val end = minOf(span.end.toInt(), text.length)
            if (start < end) addStyle(span.style(), start, end)
        }
    }

private fun PaneSpan.style() =
    SpanStyle(
        color = color?.let { Color(it.toInt()) } ?: Color.Unspecified,
        background = background?.let { Color(it.toInt()) } ?: Color.Unspecified,
        fontWeight = if (bold) FontWeight.Bold else null,
        fontStyle = if (italic) FontStyle.Italic else null,
        textDecoration = if (underline) TextDecoration.Underline else null,
    )
