package dev.imkr.app.pane

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.ui.Tipped

/**
 * What to type, as chat apps take it: one rounded field over the whole width
 * that grows with its text up to [INPUT_LINES] lines and scrolls inside after
 * that, so the pane above keeps its room, with the keyboard open too. The send
 * arrow sits in it, at its bottom right next to the last line: a tap types the
 * text and presses Enter, a long press offers to type it without Enter. The
 * keyboard symbol at its start switches to typing straight into the pane
 * ([DirectField]) and back; each visit starts with the field. When the machine
 * turns speech into text, a microphone sits before the arrow ([DictateButton]).
 * Without [PaneUiState.typing] the draft can be written, and nothing goes on.
 */
@Composable
internal fun Input(
    draft: TextFieldState,
    state: PaneUiState,
    actions: PaneActions,
) {
    val sending = state.sending
    val dictation = state.dictation
    val canSend = state.typing && !sending && draft.text.isNotEmpty()
    var direct by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(FIELD_CORNER)
    val colors = MaterialTheme.colorScheme
    val style =
        MaterialTheme.typography.bodyMedium.copy(
            fontFamily = FontFamily.Monospace,
            color = colors.onSurface,
        )
    // Each line sits centred beside the controls, the last one too as the
    // text grows: one line is as high as they are, each further line adds
    // its own height above.
    val line = with(LocalDensity.current) { style.lineHeight.toDp() }
    val text = Modifier.heightIn(min = CONTROL).padding(vertical = ((CONTROL - line) / 2).coerceAtLeast(0.dp))
    Row(
        Modifier
            .fillMaxWidth()
            .testTag(INPUT_TAG)
            .clip(shape)
            .background(colors.surfaceContainerHigh)
            .border(1.dp, colors.outline, shape)
            .padding(FIELD_PADDING),
        verticalAlignment = Alignment.Bottom,
    ) {
        DirectSwitch(direct) { direct = it }
        if (direct) {
            DirectField(state.typing, actions::direct, Modifier.weight(1f).padding(end = 12.dp).then(text))
            return@Row
        }
        Box(Modifier.weight(1f).padding(end = CONTROL_GAP).then(text), contentAlignment = Alignment.CenterStart) {
            BasicTextField(
                state = draft,
                modifier = Modifier.fillMaxWidth(),
                lineLimits = TextFieldLineLimits.MultiLine(minHeightInLines = 1, maxHeightInLines = INPUT_LINES),
                textStyle = style,
                cursorBrush = SolidColor(colors.primary),
                // Commands, not prose: the keyboard neither corrects nor capitalises.
                keyboardOptions =
                    KeyboardOptions(
                        capitalization = KeyboardCapitalization.None,
                        autoCorrectEnabled = false,
                    ),
                decorator = { field ->
                    if (draft.text.isEmpty()) {
                        Text(
                            stringResource(R.string.pane_input),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.onSurfaceVariant,
                        )
                    }
                    field()
                },
            )
        }
        if (dictation.offered) {
            DictateButton(dictation, actions)
            // Recording, the microphone is a red circle: it must not touch the arrow.
            Spacer(Modifier.width(CONTROL_GAP))
        }
        SendButton(canSend, sending, actions)
    }
}

/** The keyboard symbol: typing straight into the pane, or [on] already, back to the field. */
@Composable
private fun DirectSwitch(
    on: Boolean,
    onSwitch: (Boolean) -> Unit,
) {
    val label = stringResource(if (on) R.string.pane_direct_off else R.string.pane_direct_on)
    Tipped(label, above = true) {
        // Drawn small: without this the button would lay itself out 48 dp.
        CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides CONTROL) {
            IconToggleButton(
                checked = on,
                onCheckedChange = onSwitch,
                modifier = Modifier.size(CONTROL).semantics { contentDescription = label },
            ) {
                Icon(painterResource(R.drawable.ic_keyboard), contentDescription = null, modifier = Modifier.size(ICON))
            }
        }
    }
}

/**
 * The round send arrow: a tap types the draft with Enter; a long press opens a
 * menu to type it as it is, without Enter. It spins while typing and keeps
 * its name for a screen reader meanwhile.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SendButton(
    enabled: Boolean,
    sending: Boolean,
    actions: PaneActions,
) {
    var menu by remember { mutableStateOf(false) }
    val send = stringResource(R.string.pane_send)
    val more = stringResource(R.string.pane_send_more)
    val colors = MaterialTheme.colorScheme
    Box {
        Box(
            Modifier
                .size(CONTROL)
                .clip(CircleShape)
                .background(if (enabled) colors.primary else colors.onSurface.copy(alpha = DISABLED))
                .combinedClickable(
                    enabled = enabled,
                    role = Role.Button,
                    onLongClickLabel = more,
                    onLongClick = { menu = true },
                    onClick = { actions.send(enter = true) },
                ).semantics { contentDescription = send },
            contentAlignment = Alignment.Center,
        ) {
            if (sending) {
                CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            } else {
                Icon(
                    painterResource(R.drawable.ic_send),
                    contentDescription = null,
                    modifier = Modifier.size(ICON),
                    tint = if (enabled) colors.onPrimary else colors.onSurface.copy(alpha = DISABLED),
                )
            }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.pane_type_only)) },
                onClick = {
                    menu = false
                    actions.send(enter = false)
                },
            )
        }
    }
}

/** How faint a disabled control is, as Material's own. */
private const val DISABLED = 0.12f

/** The most lines the input shows before it scrolls inside. */
const val INPUT_LINES = 4

/** The input field, for tests. */
const val INPUT_TAG = "pane-input"

/** The send circle and the keyboard symbol, drawn; a tap still lands within 48 dp, by Compose's touch target. */
internal val CONTROL = 36.dp

/** Between the field's edge and its controls: one line high, the field is [CONTROL] and twice this high. */
private val FIELD_PADDING = 4.dp

/**
 * The field's corners: the controls' circles with [FIELD_PADDING] around them,
 * so the ones in the bottom corners keep that distance to the edge however
 * high the text grows. One line high, the field is round at both ends.
 */
private val FIELD_CORNER = CONTROL / 2 + FIELD_PADDING

/** Between the text and the controls, and between the microphone and the send circle. */
private val CONTROL_GAP = 4.dp

/**
 * From the input's end to where the lock hint over the microphone starts, and
 * the hint's gap again: the dictation line ends there while held, clear of it.
 */
internal val LOCK_HINT_CLEARANCE = FIELD_PADDING + CONTROL + CONTROL_GAP + CONTROL + LOCK_HINT_GAP

/** The controls' symbols. */
private val ICON = 20.dp
