package dev.imkr.app.talk

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.answers.TextBlocks
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.AskKind
import uniffi.imkr_mobile.TalkAsk
import uniffi.imkr_mobile.TalkQuestion

/**
 * What the agent waits for the person to say, whole: the command it wants to
 * run, its plan, or its question with the options. It is answered in the
 * terminal.
 */
@Composable
internal fun AskCard(
    asks: TalkAsk,
    onTerminal: () -> Unit,
) {
    Waits(title(asks), onTerminal) {
        // A command without a description is its own title.
        if (asks.title.isNotEmpty() && asks.title != asks.input) {
            Text(asks.title, style = MaterialTheme.typography.bodyLarge)
        }
        if (asks.input.isNotEmpty()) Command(asks.input)
        TextBlocks(asks.plan, wrapped = true)
        asks.questions.forEach { Question(it) }
        val cut = asks.cut.coerceAtMost(Int.MAX_VALUE.toULong()).toInt()
        if (cut > 0) {
            Text(pluralStringResource(R.plurals.talk_asks_cut, cut, cut), color = Honey.danger)
        }
    }
}

/** What the agent waits for, in a few words: what it [asks], or that only its terminal shows it. */
@Composable
internal fun title(asks: TalkAsk?): String =
    when (asks?.kind) {
        AskKind.PERMISSION -> stringResource(R.string.talk_asks_permission, asks.tool)
        AskKind.PLAN -> stringResource(R.string.talk_asks_plan)
        AskKind.QUESTION -> stringResource(R.string.talk_asks_question)
        null -> stringResource(R.string.talk_waits)
    }

/** The agent waits, and only its terminal shows for what: nothing is told that may not be what it asks. */
@Composable
internal fun AsksInTerminal(onTerminal: () -> Unit) {
    Waits(title(null), onTerminal) {
        Text(stringResource(R.string.talk_waits_terminal), style = MaterialTheme.typography.bodyLarge)
    }
}

/** A card that stands out, and the way to where it is answered. */
@Composable
private fun Waits(
    title: String,
    onTerminal: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        Modifier.fillMaxWidth().border(2.dp, Honey.danger, BOX).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            title,
            color = Honey.danger,
            fontWeight = FontWeight.Bold,
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.semantics { heading() },
        )
        content()
        Button(onClick = onTerminal) { Text(stringResource(R.string.talk_answer)) }
    }
}

/** What would run, its lines read from left to right whatever letters they begin with. */
@Composable
private fun Command(text: String) {
    Text(
        text,
        fontFamily = FontFamily.Monospace,
        style = MaterialTheme.typography.bodyMedium.copy(textDirection = TextDirection.Ltr),
        modifier = Modifier.fillMaxWidth().background(Honey.surface, BOX).padding(12.dp),
    )
}

/** A question and its options, numbered as the terminal numbers them. */
@Composable
private fun Question(question: TalkQuestion) {
    Text(question.text, style = MaterialTheme.typography.bodyLarge)
    if (question.many) Small(stringResource(R.string.talk_asks_many))
    question.options.forEachIndexed { at, option ->
        Column {
            Text("${at + 1}. ${option.label}", fontWeight = FontWeight.Bold)
            if (option.text.isNotEmpty()) {
                Text(
                    option.text,
                    color = Honey.muted,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(start = 18.dp),
                )
            }
        }
    }
}
