package dev.imkr.app.pane

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import dev.imkr.app.R
import dev.imkr.app.ui.problemText

/**
 * While [dictation] records the screen stays on: the screen timeout would
 * otherwise lock the phone mid-sentence. When the app leaves the front anyway
 * (power key, a call, another app), the recording ends there and what was said
 * goes to the machine, its text into the draft ([DictateStep.Leave]): nothing
 * records in the background, and nothing said is lost.
 */
@Composable
internal fun DictationAwake(
    dictation: DictationUi,
    onStep: (DictateStep) -> Unit,
) {
    val recording = dictation.phase == DictationPhase.Recording
    if (recording) {
        val view = LocalView.current
        DisposableEffect(view) {
            view.keepScreenOn = true
            onDispose { view.keepScreenOn = false }
        }
    }
    val step by rememberUpdatedState(onStep)
    val now by rememberUpdatedState(recording)
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { if (now) step(DictateStep.Leave) }
}

/**
 * The microphone, a circle as small as the send arrow, used as voice messages
 * in chat apps: held, it records and letting go sends the recording to the
 * machine, its text into the field; slid up while held, or just tapped, it
 * locks and records on without the finger; slid left while held, the
 * recording is thrown away. Locked, it turns into a stop button with a
 * cancel button beside it. The first press asks for the microphone; until
 * then nothing records. A screen reader starts a locked recording with one
 * activation and stops it with the next.
 */
@Composable
internal fun DictateButton(
    dictation: DictationUi,
    actions: PaneActions,
) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    val ask =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (!granted) {
                // Android stops explaining once it will not ask again.
                val forGood = activity?.shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO) == false
                actions.dictate(DictateStep.Refused(forGood))
            }
        }
    val allowed = {
        context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    }
    val current by rememberUpdatedState(actions)
    val said = { step: DictateStep -> current.dictate(step) }
    val askFor = { ask.launch(Manifest.permission.RECORD_AUDIO) }
    val phase = dictation.phase
    val recording = phase == DictationPhase.Recording
    val locked = recording && dictation.locked
    // Read while a press goes on: locking must not restart the press.
    val lockedNow by rememberUpdatedState(locked)
    val label = stringResource(if (locked) R.string.pane_dictate_stop else R.string.pane_dictate)
    val colors = MaterialTheme.colorScheme
    if (locked) CancelDictation { said(DictateStep.Cancel) }
    Box(
        Modifier
            .size(CONTROL)
            .clip(CircleShape)
            .background(if (recording) colors.error else Color.Transparent)
            .testTag(DICTATE_TAG)
            .pointerInput(phase == DictationPhase.Turning) {
                if (phase == DictationPhase.Turning) return@pointerInput
                val gesture = { HoldGesture(LOCK_SLIDE.toPx(), CANCEL_SLIDE.toPx(), TAP_MILLIS) }
                awaitEachGesture {
                    val down = awaitFirstDown()
                    when {
                        lockedNow -> if (waitForUpOrCancellation() != null) said(DictateStep.Stop)
                        !allowed() -> askFor()
                        else -> follow(down, gesture(), said)
                    }
                }
            }.semantics {
                contentDescription = label
                role = Role.Button
                onClick {
                    activate(recording, allowed(), askFor, said)
                    true
                }
            },
        contentAlignment = Alignment.Center,
    ) { MicrophoneSymbol(phase, locked) }
}

/** A spinner while [phase] is turning speech into text, a stop square when [locked], else the microphone. */
@Composable
private fun MicrophoneSymbol(
    phase: DictationPhase,
    locked: Boolean,
) {
    val colors = MaterialTheme.colorScheme
    if (phase == DictationPhase.Turning) {
        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
    } else {
        Icon(
            painterResource(if (locked) R.drawable.ic_stop else R.drawable.ic_mic),
            contentDescription = null,
            modifier = Modifier.size(20.dp),
            tint = if (phase == DictationPhase.Recording) colors.onError else colors.onSurfaceVariant,
        )
    }
}

/**
 * A screen reader's activation, which is a tap: [recording], it stops; without
 * the microphone [allowed], it asks for it; else it starts a locked recording.
 */
private fun activate(
    recording: Boolean,
    allowed: Boolean,
    ask: () -> Unit,
    said: (DictateStep) -> Unit,
) {
    when {
        recording -> {
            said(DictateStep.Stop)
        }

        !allowed -> {
            ask()
        }

        else -> {
            said(DictateStep.Start)
            said(DictateStep.Lock)
        }
    }
}

/**
 * Follows one press from [down] to its end through [gesture], saying each
 * step it decides: lifted, slid far enough, or taken away (the system
 * cancelled it, another gesture took it, or the button left the screen:
 * Compose then lifts it consumed).
 */
private suspend fun AwaitPointerEventScope.follow(
    down: PointerInputChange,
    gesture: HoldGesture,
    said: (DictateStep) -> Unit,
) {
    said(gesture.down())
    down.consume()
    while (true) {
        val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id }
        when {
            change == null || (change.changedToUpIgnoreConsumed() && change.isConsumed) -> {
                gesture.takenAway()?.let(said)
                return
            }

            change.changedToUp() -> {
                gesture.up(change.uptimeMillis - down.uptimeMillis)?.let(said)
                return
            }

            else -> {
                val moved = change.position - down.position
                gesture.move(moved.x, moved.y)?.let(said)
                change.consume()
            }
        }
    }
}

/** Throws a locked recording away: nothing goes to the machine. */
@Composable
private fun CancelDictation(onCancel: () -> Unit) {
    val label = stringResource(R.string.pane_dictate_cancel)
    Box(
        Modifier
            .size(CONTROL)
            .clip(CircleShape)
            .testTag(DICTATE_CANCEL_TAG)
            .clickable(role = Role.Button, onClick = onCancel)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painterResource(R.drawable.ic_close),
            contentDescription = null,
            modifier = Modifier.size(20.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** What dictation has to say over the input: listening, turning, or why it did not work. */
@Composable
internal fun DictationLine(
    dictation: DictationUi,
    onStep: (DictateStep) -> Unit,
) {
    DictationAwake(dictation, onStep)
    val colors = MaterialTheme.colorScheme
    val style = MaterialTheme.typography.bodySmall
    val problem = dictation.problem
    val note = dictation.note
    when {
        dictation.phase == DictationPhase.Recording -> {
            val seconds = dictation.seconds
            val time = "${seconds / SECONDS_A_MINUTE}:${(seconds % SECONDS_A_MINUTE).toString().padStart(2, '0')}"
            val locked = dictation.locked
            // The lock: open while held (slide up to close it), shut once locked.
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Icon(
                    painterResource(if (locked) R.drawable.ic_lock else R.drawable.ic_lock_open),
                    contentDescription = null,
                    modifier = Modifier.size(16.dp).testTag(if (locked) DICTATE_LOCKED_TAG else DICTATE_HELD_TAG),
                    tint = colors.error,
                )
                val says = if (locked) R.string.pane_dictate_locked else R.string.pane_dictate_listening
                Text(stringResource(says, time), color = colors.error, style = style)
            }
        }

        dictation.phase == DictationPhase.Turning -> {
            Text(stringResource(R.string.pane_dictate_turning), color = colors.onSurfaceVariant, style = style)
        }

        problem != null -> {
            Text(problemText(problem), color = colors.error, style = style)
        }

        note != null -> {
            val color = if (note == DictationNote.LimitReached) colors.onSurfaceVariant else colors.error
            Text(noteText(note, dictation.limitSeconds), color = color, style = style)
        }
    }
}

@Composable
private fun noteText(
    note: DictationNote,
    limitSeconds: Int,
): String =
    when (note) {
        DictationNote.TooShort -> {
            stringResource(R.string.pane_dictate_short)
        }

        DictationNote.Refused -> {
            stringResource(R.string.pane_dictate_refused)
        }

        DictationNote.RefusedForGood -> {
            stringResource(R.string.pane_dictate_refused_for_good)
        }

        DictationNote.LimitReached -> {
            val minutes = limitSeconds / SECONDS_A_MINUTE
            pluralStringResource(R.plurals.pane_dictate_limit, minutes, minutes)
        }

        DictationNote.NothingHeard -> {
            stringResource(R.string.pane_dictate_nothing)
        }
    }

private const val SECONDS_A_MINUTE = 60

/** Slid up this far while held, the recording locks. */
private val LOCK_SLIDE = 56.dp

/** Slid left this far while held, the recording is thrown away. */
private val CANCEL_SLIDE = 80.dp

/**
 * Lifted sooner than this, a press was a tap and locks. Longer than the
 * shortest recording dictation sends, so a held one is never too short.
 */
private const val TAP_MILLIS = 400L

/** The microphone, for tests. */
const val DICTATE_TAG = "pane-dictate"

/** The cancel button beside a locked microphone, for tests. */
const val DICTATE_CANCEL_TAG = "pane-dictate-cancel"

/** The open lock over the input while the microphone is held, for tests. */
const val DICTATE_HELD_TAG = "pane-dictate-held"

/** The shut lock over the input while the microphone is locked, for tests. */
const val DICTATE_LOCKED_TAG = "pane-dictate-locked"
