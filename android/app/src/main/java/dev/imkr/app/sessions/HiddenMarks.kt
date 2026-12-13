package dev.imkr.app.sessions

import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import dev.imkr.app.R
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey

/**
 * What goes on behind a shut row, as the sidebar's shut tabs say it: `?N`
 * for open questions in the accent, then each state's glyph in its colour
 * with how many agents are in it — `?1 ◆2 ●5`.
 */
internal fun hiddenMarks(summary: Summary): AnnotatedString =
    buildAnnotatedString {
        val parts = mutableListOf<Pair<String, SpanStyle>>()
        if (summary.questions > 0) {
            parts += "?${summary.questions}" to SpanStyle(color = Honey.accent, fontWeight = FontWeight.Bold)
        }
        for ((state, count) in summary.shown) {
            val look = Glyphs.look(state)
            parts += "${look.glyph}$count" to look.style
        }
        parts.forEachIndexed { i, (text, style) ->
            if (i > 0) append(" ")
            withStyle(style) { append(text) }
        }
    }

/**
 * What a screen reader says for [summary]: "Under it: 2 open questions, 1
 * waiting, 3 working"; `null` when it is empty.
 */
@Composable
internal fun hiddenSaid(summary: Summary): String? {
    if (summary.isEmpty) return null
    val questions =
        if (summary.questions > 0) {
            listOf(pluralStringResource(R.plurals.sessions_hidden_questions, summary.questions, summary.questions))
        } else {
            emptyList()
        }
    val agents =
        summary.shown.map { (state, count) ->
            stringResource(R.string.sessions_hidden_agents, count, stringResource(state.label))
        }
    return stringResource(R.string.sessions_hidden_said, (questions + agents).joinToString(", "))
}

/** [summary] after a shut row's name, said in words; nothing when it is empty. */
@Composable
internal fun HiddenMarks(
    summary: Summary,
    modifier: Modifier = Modifier,
) {
    val said = hiddenSaid(summary) ?: return
    Text(
        hiddenMarks(summary),
        style = Mono,
        maxLines = 1,
        modifier = modifier.clearAndSetSemantics { contentDescription = said },
    )
}
