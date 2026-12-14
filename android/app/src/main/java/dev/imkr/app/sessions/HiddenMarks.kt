package dev.imkr.app.sessions

import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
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
import dev.imkr.app.ui.SymbolsFont

/**
 * The mark for the sessions under a row, as the sidebar draws it with
 * `nerd_font` (src/sidebar.rs `below_marks`): a bee in the colour of the most
 * urgent state among them and how many are in it — `󰾡3`.
 */
internal fun hiveMark(hive: Hive): AnnotatedString =
    buildAnnotatedString {
        val look = Glyphs.look(hive.state)
        val weight = if (look.bold) FontWeight.Bold else null
        val style = SpanStyle(color = Glyphs.stateColor(hive.state), fontWeight = weight)
        withStyle(style) {
            withStyle(SpanStyle(fontFamily = SymbolsFont)) { append(Glyphs.BEE) }
            append("${hive.count}")
        }
    }

/**
 * What a screen reader says for [summary]: "Under it: 2 open questions, 1
 * waiting, 3 working", each agent counted while shut; an open row's mark, of
 * sessions, "Under it: 2 working". `null` when it is empty.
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
    val shown = summary.shown.ifEmpty { listOfNotNull(summary.hive?.let { it.state to it.count }) }
    val agents =
        shown.map { (state, count) ->
            stringResource(R.string.sessions_hidden_agents, count, stringResource(state.label))
        }
    return stringResource(R.string.sessions_hidden_said, (questions + agents).joinToString(", "))
}

/**
 * [summary] at a row's right: the questions under a shut row as their chip,
 * whose tap opens the row ([onOpen]) to show whose they are, then the bee
 * ([hiveMark]); said in words. Nothing when it is empty.
 */
@Composable
internal fun HiddenMarks(
    summary: Summary,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val said = hiddenSaid(summary) ?: return
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        if (summary.questions > 0) {
            val label = pluralStringResource(R.plurals.sessions_hidden_questions, summary.questions, summary.questions)
            QuestionsChip(summary.questions, label, onOpen)
        }
        summary.hive?.let { hive ->
            Text(
                hiveMark(hive),
                style = Mono,
                maxLines = 1,
                modifier = Modifier.clearAndSetSemantics { contentDescription = said },
            )
        }
    }
}
