package dev.imkr.app.pane

import androidx.annotation.StringRes
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.imkr.app.R
import dev.imkr.app.ui.problemText
import uniffi.imkr_mobile.PaneKey

/** A pane's text, and what to type into it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PaneScreen(
    label: String,
    state: PaneUiState,
    draft: TextFieldState,
    actions: PaneActions,
    modifier: Modifier = Modifier,
) {
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(label) },
                navigationIcon = {
                    IconButton(onClick = actions::back) {
                        Icon(
                            painterResource(R.drawable.ic_back),
                            contentDescription = stringResource(R.string.pane_back),
                        )
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding(),
        ) {
            PaneText(state.text, Modifier.weight(1f).fillMaxWidth())
            Column(
                Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                state.readProblem?.let { Problem(stringResource(R.string.pane_stale, problemText(it))) }
                state.sendProblem?.let { Problem(problemText(it)) }
                KeyBar(enabled = !state.sending, onKey = actions::key)
                OutlinedTextField(
                    state = draft,
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text(stringResource(R.string.pane_input)) },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    // Commands, not prose: the keyboard neither corrects nor capitalises.
                    keyboardOptions =
                        KeyboardOptions(
                            capitalization = KeyboardCapitalization.None,
                            autoCorrectEnabled = false,
                        ),
                )
                val canSend = !state.sending && draft.text.isNotEmpty()
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedButton(onClick = { actions.send(enter = false) }, enabled = canSend) {
                        Text(stringResource(R.string.pane_type))
                    }
                    Button(onClick = { actions.send(enter = true) }, enabled = canSend) {
                        Text(stringResource(R.string.pane_send))
                    }
                    if (state.sending) CircularProgressIndicator(Modifier.padding(start = 8.dp))
                }
            }
        }
    }
}

/** The text as the terminal shows it: no wrapping, the bottom line in view. */
@Composable
private fun PaneText(
    text: String?,
    modifier: Modifier,
) {
    if (text == null) {
        Box(modifier, contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        return
    }
    // Reverse scrolling starts at the end and stays there as lines come in.
    Box(
        modifier
            .verticalScroll(rememberScrollState(), reverseScrolling = true)
            .horizontalScroll(rememberScrollState())
            .padding(12.dp),
    ) {
        Text(text, fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 17.sp, softWrap = false)
    }
}

@Composable
private fun Problem(text: String) {
    Text(text, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
}

/** A key of the key bar; [said] is what a screen reader says for a symbol. */
private data class KeyButton(
    val key: PaneKey,
    @param:StringRes val label: Int,
    @param:StringRes val said: Int? = null,
)

private val KEYS =
    listOf(
        KeyButton(PaneKey.ESC, R.string.key_esc),
        KeyButton(PaneKey.TAB, R.string.key_tab),
        KeyButton(PaneKey.UP, R.string.key_up, R.string.key_up_said),
        KeyButton(PaneKey.DOWN, R.string.key_down, R.string.key_down_said),
        KeyButton(PaneKey.LEFT, R.string.key_left, R.string.key_left_said),
        KeyButton(PaneKey.RIGHT, R.string.key_right, R.string.key_right_said),
        KeyButton(PaneKey.ENTER, R.string.key_enter),
        KeyButton(PaneKey.CTRL_C, R.string.key_ctrl_c),
    )

@Composable
private fun KeyBar(
    enabled: Boolean,
    onKey: (PaneKey) -> Unit,
) {
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        for (button in KEYS) {
            val said = button.said?.let { stringResource(it) }
            OutlinedButton(
                onClick = { onKey(button.key) },
                enabled = enabled,
                modifier = if (said == null) Modifier else Modifier.semantics { contentDescription = said },
            ) {
                Text(stringResource(button.label))
            }
        }
    }
}
