package dev.imkr.app.talk

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.answers.TextBlocks
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.TalkBy
import uniffi.imkr_mobile.TalkNote
import uniffi.imkr_mobile.TalkRow
import uniffi.imkr_mobile.TalkWhat
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

/** One [row] of a conversation; [onOpen] shows all of a row or step that has more. */
@Composable
internal fun TalkRowView(
    row: TalkRow,
    onOpen: ((ULong) -> Unit)?,
) {
    Column(Modifier.fillMaxWidth()) {
        when (val what = row.what) {
            is TalkWhat.Prompt -> Prompt(what, row.at)
            is TalkWhat.Said -> SelectionContainer { TextBlocks(what.blocks) }
            is TalkWhat.Thought -> Thought(what.text, whole = onOpen == null)
            is TalkWhat.Steps -> Steps(what) { onOpen?.invoke(it) }
            is TalkWhat.Note -> Note(what)
        }
        if (row.cut && onOpen != null) {
            TextButton(onClick = { onOpen(row.order) }) { Text(stringResource(R.string.talk_all)) }
        }
    }
}

/** What the agent was told: an edge in the colour of who said it. */
@Composable
private fun Prompt(
    prompt: TalkWhat.Prompt,
    at: ULong,
) {
    val color =
        when (prompt.by) {
            TalkBy.USER -> Honey.accent
            TalkBy.AGENT -> Honey.cyan
            TalkBy.JOB, TalkBy.IMKR, TalkBy.OTHER -> Honey.subtle
        }
    Edged(color) {
        val facts =
            listOfNotNull(
                prompt.address ?: stringResource(name(prompt.by)),
                clock(at),
                stringResource(R.string.talk_queued).takeIf { prompt.queued },
            )
        Small(facts.joinToString(" · "))
        if (prompt.text.isNotEmpty()) {
            SelectionContainer { Text(prompt.text, style = MaterialTheme.typography.bodyLarge) }
        }
        val images = prompt.images.toInt()
        if (images > 0) Small(pluralStringResource(R.plurals.talk_images, images, images))
    }
}

private fun name(by: TalkBy): Int =
    when (by) {
        TalkBy.USER -> R.string.talk_you
        TalkBy.AGENT -> R.string.talk_by_agent
        TalkBy.JOB -> R.string.talk_by_job
        TalkBy.IMKR -> R.string.talk_by_imkr
        TalkBy.OTHER -> R.string.talk_by_other
    }

/** What the agent thought: its beginning, a tap shows the rest. */
@Composable
private fun Thought(
    text: String,
    whole: Boolean,
) {
    var open by rememberSaveable { mutableStateOf(whole) }
    Column(Modifier.foldable(open) { open = it }) {
        Small(stringResource(R.string.talk_thought))
        Text(
            text,
            color = Honey.muted,
            fontStyle = FontStyle.Italic,
            style = MaterialTheme.typography.bodyMedium,
            maxLines = if (open) Int.MAX_VALUE else THOUGHT_LINES,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Something that happened to the conversation itself. */
@Composable
private fun Note(note: TalkWhat.Note) {
    val word =
        when (note.kind) {
            TalkNote.COMPACTED -> R.string.talk_compacted
            TalkNote.INTERRUPTED -> R.string.talk_interrupted
            TalkNote.ERROR -> R.string.talk_error
            TalkNote.COMMAND -> R.string.talk_command
        }
    val color = if (note.kind == TalkNote.ERROR) Honey.magenta else Honey.subtle
    Edged(color) {
        Small(stringResource(word))
        if (note.text.isNotEmpty()) {
            Text(note.text, color = Honey.muted, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

/** [content] beside a thin edge of [color]. */
@Composable
private fun Edged(
    color: Color,
    content: @Composable ColumnScope.() -> Unit,
) {
    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
        VerticalDivider(Modifier.fillMaxHeight(), thickness = 3.dp, color = color)
        Column(
            Modifier.padding(start = 12.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
            content = content,
        )
    }
}

@Composable
internal fun Small(text: String) {
    Text(text, color = Honey.muted, style = MaterialTheme.typography.labelMedium)
}

/** A tap opens or folds it away. */
@Composable
internal fun Modifier.foldable(
    open: Boolean,
    onChange: (Boolean) -> Unit,
): Modifier {
    val label = stringResource(if (open) R.string.talk_fold else R.string.talk_open)
    return clickable(onClickLabel = label, role = Role.Button) { onChange(!open) }
}

/** The time of day at [seconds] since 1970, `null` when not known. */
private fun clock(seconds: ULong): String? =
    seconds.toLong().takeIf { it > 0 }?.let {
        DateTimeFormatter
            .ofLocalizedTime(FormatStyle.SHORT)
            .withZone(ZoneId.systemDefault())
            .format(Instant.ofEpochSecond(it))
    }

internal val BOX = RoundedCornerShape(8.dp)
private const val THOUGHT_LINES = 2
