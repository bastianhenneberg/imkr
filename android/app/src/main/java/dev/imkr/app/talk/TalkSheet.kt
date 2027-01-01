package dev.imkr.app.talk

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.LineKind
import uniffi.imkr_mobile.TalkFile
import uniffi.imkr_mobile.TalkLine
import uniffi.imkr_mobile.TalkRow
import uniffi.imkr_mobile.TalkWhat
import uniffi.imkr_mobile.TalkWhole

/**
 * A row or step with all that is known of it, over the conversation. Like
 * every dialog of the app it takes FLAG_SECURE from the pane's window.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TalkSheet(
    opened: Opened,
    onShut: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onShut,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        TalkSheetContent(opened)
    }
}

@Composable
internal fun TalkSheetContent(opened: Opened) {
    val whole = opened.whole
    val problem = opened.problem
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        when {
            problem != null -> {
                Text(problemText(problem), color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
            }

            whole == null -> {
                CircularProgressIndicator(Modifier.padding(32.dp))
            }

            // Line by line: a result can have thousands.
            else -> {
                LazyColumn(
                    Modifier.fillMaxWidth(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
                ) {
                    when (whole) {
                        is TalkWhole.Row -> row(whole.parts)
                        is TalkWhole.Step -> step(whole)
                    }
                }
            }
        }
    }
}

/** A row in the parts the core gives it in: in one it can be taller than is good to draw. */
private fun LazyListScope.row(parts: List<TalkRow>) {
    itemsIndexed(parts) { at, part ->
        // The edge of the others is one line.
        val gap = if (part.what is TalkWhat.Said) 12.dp else 0.dp
        Box(Modifier.padding(bottom = gap)) { TalkRowView(part, onOpen = null, goesOn = at > 0) }
    }
}

private fun LazyListScope.step(whole: TalkWhole.Step) {
    item {
        Column(Modifier.padding(bottom = 4.dp)) {
            StepTitle(whole.step, lines = Int.MAX_VALUE)
            took(whole.step)?.let { Small(it) }
        }
    }
    printed(R.string.talk_given, whole.input)
    whole.files.forEach { file(it) }
    printed(R.string.talk_gave, whole.result)
    if (whole.cut) {
        item {
            Text(
                stringResource(R.string.talk_not_everything),
                color = Honey.muted,
                modifier = Modifier.padding(top = 12.dp),
            )
        }
    }
}

/** [text] as a program has it, under its [title]; nothing when there is none. */
private fun LazyListScope.printed(
    title: Int,
    text: String,
) {
    if (text.isBlank()) return
    item { Heading(stringResource(title)) }
    items(text.trimEnd().lines().flatMap(::pieces)) { Printed(it, Honey.text, Color.Transparent) }
}

private fun LazyListScope.file(file: TalkFile) {
    item {
        val changed = stringResource(R.string.talk_changed, file.added.toInt(), file.removed.toInt())
        Heading("${file.path}  $changed")
    }
    items(file.lines) { Changed(it) }
}

/** A line of a change: its sign as well as its colour says which. */
@Composable
private fun Changed(line: TalkLine) {
    when (line.kind) {
        LineKind.ADDED -> Printed("+ ${line.text}", Honey.success, Honey.success.copy(alpha = TINT))
        LineKind.REMOVED -> Printed("\u2212 ${line.text}", Honey.danger, Honey.danger.copy(alpha = TINT))
        LineKind.SAME -> Printed("  ${line.text}", Honey.text, Color.Transparent)
        LineKind.PLACE -> Printed(line.text, Honey.muted, Color.Transparent)
    }
}

@Composable
private fun Heading(text: String) {
    Text(
        text,
        fontWeight = FontWeight.Bold,
        style = MaterialTheme.typography.titleSmall,
        modifier = Modifier.padding(top = 16.dp, bottom = 4.dp).semantics { heading() },
    )
}

@Composable
private fun Printed(
    line: String,
    color: Color,
    background: Color,
) {
    Text(
        line,
        color = color,
        fontFamily = FontFamily.Monospace,
        style = MaterialTheme.typography.bodySmall.copy(textDirection = TextDirection.Ltr),
        modifier = Modifier.fillMaxWidth().background(background),
    )
}

/** [line] in parts that can be laid out one at a time: what a tool was given can be a single endless line. */
internal fun pieces(line: String): List<String> {
    if (line.length <= PIECE) return listOf(line)
    val ends = mutableListOf(0)
    while (ends.last() < line.length) {
        val end = (ends.last() + PIECE).coerceAtMost(line.length)
        // Not between the two halves of a character.
        ends += if (end < line.length && line[end].isLowSurrogate()) end - 1 else end
    }
    return ends.zipWithNext { from, to -> line.substring(from, to) }
}

/** How many characters of a line are laid out as one. */
private const val PIECE = 1000
private const val TINT = 0.12f
