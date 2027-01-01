package dev.imkr.app.pane

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import dev.imkr.app.R

/**
 * Typing straight into the pane: the keyboard opens, and every key goes on
 * at once, through [onTyped], instead of into a draft. The field never keeps
 * what was typed: each change is turned into [Typed] and taken back, so the
 * one character it holds is always there for Backspace to delete — on an
 * empty field a keyboard sends Backspace nowhere. The keyboard is asked for
 * no suggestions and no corrections (as for a password: nothing it learns
 * from either); should it still compose a word, only what a change adds to
 * the text it replaces goes on, so nothing is typed twice. Not [enabled],
 * nothing goes on, and the field says so.
 */
@OptIn(ExperimentalFoundationApi::class) // the changes a keyboard made, one by one
@Composable
internal fun DirectField(
    enabled: Boolean,
    onTyped: (List<Typed>) -> Unit,
    modifier: Modifier = Modifier,
) {
    val typed by rememberUpdatedState(if (enabled) onTyped else { _ -> })
    val state = remember { TextFieldState(HELD) }
    val takeBack =
        remember {
            InputTransformation {
                val changes =
                    (0 until changes.changeCount).flatMap { i ->
                        val was = changes.getOriginalRange(i)
                        val now = changes.getRange(i)
                        typedBetween(
                            originalText.subSequence(was.start, was.end),
                            asCharSequence().subSequence(now.start, now.end),
                        )
                    }
                revertAllChanges()
                if (changes.isNotEmpty()) typed(changes)
            }
        }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val colors = MaterialTheme.colorScheme
    BasicTextField(
        state = state,
        modifier = modifier.focusRequester(focus).testTag(DIRECT_TAG),
        inputTransformation = takeBack,
        lineLimits = TextFieldLineLimits.MultiLine(minHeightInLines = 1, maxHeightInLines = 1),
        textStyle =
            MaterialTheme.typography.bodyMedium.copy(
                fontFamily = FontFamily.Monospace,
                color = colors.onSurface,
            ),
        cursorBrush = SolidColor(colors.primary),
        keyboardOptions =
            KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Password,
            ),
        decorator = { field ->
            Text(
                stringResource(if (enabled) R.string.pane_direct_hint else R.string.pane_direct_held),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.onSurfaceVariant,
            )
            field()
        },
    )
}

/** What the direct field always holds, for Backspace to have something to delete. */
private const val HELD = " "

/** The direct field, for tests. */
const val DIRECT_TAG = "pane-direct"
