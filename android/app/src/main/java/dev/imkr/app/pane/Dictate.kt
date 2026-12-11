package dev.imkr.app.pane

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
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
import dev.imkr.app.R
import dev.imkr.app.ui.problemText

/**
 * The microphone, a circle as small as the send arrow: held, it records; let
 * go, the recording goes to the machine and its text into the field. The first
 * press asks for the microphone; until then nothing records. A screen reader
 * starts with one activation and stops with the next.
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
    val phase = dictation.phase
    val label = stringResource(R.string.pane_dictate)
    val colors = MaterialTheme.colorScheme
    val recording = phase == DictationPhase.Recording
    Box(
        Modifier
            .size(CONTROL)
            .clip(CircleShape)
            .background(if (recording) colors.error else Color.Transparent)
            .testTag(DICTATE_TAG)
            .pointerInput(phase == DictationPhase.Turning) {
                if (phase == DictationPhase.Turning) return@pointerInput
                detectTapGestures(onPress = {
                    if (!allowed()) {
                        ask.launch(Manifest.permission.RECORD_AUDIO)
                        return@detectTapGestures
                    }
                    current.dictate(DictateStep.Start)
                    current.dictate(if (tryAwaitRelease()) DictateStep.Stop else DictateStep.Cancel)
                })
            }.semantics {
                contentDescription = label
                role = Role.Button
                onClick {
                    when {
                        recording -> current.dictate(DictateStep.Stop)
                        !allowed() -> ask.launch(Manifest.permission.RECORD_AUDIO)
                        else -> current.dictate(DictateStep.Start)
                    }
                    true
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        if (phase == DictationPhase.Turning) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        } else {
            Icon(
                painterResource(R.drawable.ic_mic),
                contentDescription = null,
                modifier = Modifier.size(20.dp),
                tint = if (recording) colors.onError else colors.onSurfaceVariant,
            )
        }
    }
}

/** What dictation has to say over the input: listening, turning, or why it did not work. */
@Composable
internal fun DictationLine(dictation: DictationUi) {
    val colors = MaterialTheme.colorScheme
    val style = MaterialTheme.typography.bodySmall
    val problem = dictation.problem
    val note = dictation.note
    when {
        dictation.phase == DictationPhase.Recording -> {
            val seconds = dictation.seconds
            val time = "${seconds / SECONDS_A_MINUTE}:${(seconds % SECONDS_A_MINUTE).toString().padStart(2, '0')}"
            Text(stringResource(R.string.pane_dictate_listening, time), color = colors.error, style = style)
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
        DictationNote.HoldLonger -> {
            stringResource(R.string.pane_dictate_hold)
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

/** The microphone, for tests. */
const val DICTATE_TAG = "pane-dictate"
