package dev.imkr.app.sessions

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.SymbolsFont
import dev.imkr.app.ui.appendWithSymbols
import uniffi.imkr_mobile.AgentState

/** How wide the symbols' column is; the meanings start after it. */
private val SYMBOL_WIDTH = 72.dp

/**
 * What the session list's symbols mean, a line each, drawn as the list draws
 * them — the same as the sidebar's legend in `Ctrl+B ?` (src/sidebar.rs
 * `legend`): an agent's circle in each state's colour, the keeper, the bee
 * before a name, the bee with a number for the sessions under a row, the
 * questions button and the tree's lines.
 */
@Composable
fun SymbolsLegend(modifier: Modifier = Modifier) {
    Column(modifier) {
        for ((state, meaning) in STATES) {
            val look = Glyphs.dot(state, 1)
            Entry(stringResource(meaning)) {
                Text(buildAnnotatedString { withStyle(look.style) { appendWithSymbols(look.glyph) } }, style = Mono)
            }
        }
        Entry(stringResource(R.string.legend_keeper)) {
            Icon(painterResource(R.drawable.ic_keeper), null, tint = Honey.text, modifier = Modifier.width(ICON))
            Text(" name", style = Mono, color = Honey.text, fontWeight = FontWeight.Bold)
        }
        Entry(stringResource(R.string.legend_bee)) {
            Text(Glyphs.BEE, style = Mono.copy(fontFamily = SymbolsFont), color = Honey.text)
            Text(" name", style = Mono, color = Honey.text, fontWeight = FontWeight.Bold)
        }
        Entry(stringResource(R.string.legend_hive)) {
            Text(
                buildAnnotatedString {
                    append(hiveMark(AT_WORK))
                    append(" ")
                    append(hiveMark(WAITS))
                },
                style = Mono,
            )
        }
        Entry(stringResource(R.string.legend_questions)) {
            QuestionsChip(2, stringResource(R.string.legend_questions), onClick = null)
        }
        Entry(stringResource(R.string.legend_lines)) {
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = Tint.State(AgentState.BLOCKED).color())) { append("├ ") }
                    withStyle(SpanStyle(color = Tint.State(AgentState.WORKING).color())) { append("└ ") }
                },
                style = Mono,
            )
        }
    }
}

/** A symbol in its column, then what it means; said as the meaning alone. */
@Composable
private fun Entry(
    meaning: String,
    symbol: @Composable () -> Unit,
) {
    Row(
        Modifier.padding(vertical = 4.dp).clearAndSetSemantics { contentDescription = meaning },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.width(SYMBOL_WIDTH), verticalAlignment = Alignment.CenterVertically) { symbol() }
        Text(meaning)
    }
}

/** The bee's examples, as its meaning names them: three at work, one waits. */
private val AT_WORK = Hive(AgentState.WORKING, 3)
private val WAITS = Hive(AgentState.BLOCKED, 1)

/** Each state an agent's circle shows, and what it means. */
private val STATES =
    listOf(
        AgentState.WORKING to R.string.legend_working,
        AgentState.BACKGROUND to R.string.legend_background,
        AgentState.BLOCKED to R.string.legend_blocked,
        AgentState.FAILED to R.string.legend_failed,
        AgentState.DONE to R.string.legend_done,
        AgentState.IDLE to R.string.legend_idle,
    )
