package dev.imkr.app.talk

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.StepState
import uniffi.imkr_mobile.TalkStep
import uniffi.imkr_mobile.TalkWhat

/** What the agent did between its words: one line, a tap shows each step. A single step shows at once. */
@Composable
internal fun Steps(
    what: TalkWhat.Steps,
    onOpen: (ULong) -> Unit,
) {
    var open by rememberSaveable { mutableStateOf(false) }
    val single = what.steps.singleOrNull()
    Column(Modifier.fillMaxWidth().background(Honey.surface, BOX)) {
        if (single == null) {
            Column(Modifier.fillMaxWidth().foldable(open) { open = it }.padding(horizontal = 12.dp, vertical = 10.dp)) {
                StepsLine(what)
                // While it is at it: what it does.
                what.steps
                    .lastOrNull()
                    ?.takeIf { it.state == StepState.RUNNING && !open }
                    ?.let { StepTitle(it) }
            }
        }
        if (open || single != null) what.steps.forEach { step -> Step(step) { onOpen(step.order) } }
    }
}

/** `12 steps · 3 files +84 −12 · 1 failed`. */
@Composable
private fun StepsLine(what: TalkWhat.Steps) {
    val steps = pluralStringResource(R.plurals.talk_steps, what.steps.size, what.steps.size)
    val files = what.files.toInt()
    val changed = if (files > 0) pluralStringResource(R.plurals.talk_files, files, files) else null
    val lines = stringResource(R.string.talk_changed, what.added.toInt(), what.removed.toInt())
    val failed =
        what.failed
            .toInt()
            .takeIf { it > 0 }
            ?.let { pluralStringResource(R.plurals.talk_failed, it, it) }
    Text(
        buildAnnotatedString {
            append(steps)
            changed?.let { append(" · $it $lines") }
            failed?.let {
                append(" · ")
                withStyle(SpanStyle(color = Honey.magenta)) { append(it) }
            }
        },
        color = Honey.muted,
        style = MaterialTheme.typography.bodyMedium,
    )
}

/** One step: how it went, its tool and what for; a tap shows all of it. */
@Composable
private fun Step(
    step: TalkStep,
    onClick: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp)
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        StepTitle(step, Modifier.weight(1f))
        took(step)?.let { Small(it) }
    }
}

/** `✓ Bash Run the tests`. */
@Composable
internal fun StepTitle(
    step: TalkStep,
    modifier: Modifier = Modifier,
    lines: Int = 2,
) {
    val look = look(step.state)
    val said = stringResource(look.word)
    Text(
        buildAnnotatedString {
            withStyle(SpanStyle(color = look.color, fontWeight = FontWeight.Bold)) { append("${look.glyph} ") }
            withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(step.tool) }
            if (step.title.isNotEmpty()) append("  ${step.title}")
        },
        style = MaterialTheme.typography.bodyMedium,
        maxLines = lines,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier.semantics { stateDescription = said },
    )
}

/** How a step's state looks, and what it is called. */
private class StepLook(
    val glyph: String,
    val color: Color,
    val word: Int,
)

private fun look(state: StepState): StepLook =
    when (state) {
        StepState.RUNNING -> StepLook("✻", Honey.accent, R.string.talk_step_running)
        StepState.DONE -> StepLook("✓", Honey.success, R.string.talk_step_done)
        StepState.FAILED -> StepLook("✗", Honey.magenta, R.string.talk_step_failed)
        StepState.REFUSED -> StepLook("⊘", Honey.danger, R.string.talk_step_refused)
        StepState.STOPPED -> StepLook("■", Honey.muted, R.string.talk_step_stopped)
    }

/** How long [step] took, where that says something. */
@Composable
internal fun took(step: TalkStep): String? {
    val seconds = step.seconds?.toLong()?.takeIf { it > 0 } ?: return null
    return if (seconds < MINUTE) {
        stringResource(R.string.talk_seconds, seconds)
    } else {
        stringResource(R.string.talk_minutes, seconds / MINUTE, seconds % MINUTE)
    }
}

private const val MINUTE = 60L
