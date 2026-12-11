package dev.imkr.app.pane

import android.content.ClipData
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.core.Problem
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.problemText
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.PaneNote

/**
 * The pane's notepad over it, from the notes button in its bar: the notes
 * `Ctrl+B t` keeps at the computer, those handed over struck through. Like
 * every dialog of the app it takes FLAG_SECURE from the pane's window.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Notepad(
    state: NotesUiState,
    draft: TextFieldState,
    actions: NotesActions,
) {
    ModalBottomSheet(
        onDismissRequest = actions::close,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        NotepadContent(state, draft, actions)
    }
}

/** What the notepad shows: its notes, why something failed, and the field for a new note. */
@Composable
internal fun NotepadContent(
    state: NotesUiState,
    draft: TextFieldState,
    actions: NotesActions,
) {
    Column(
        Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(stringResource(R.string.notes_title), style = MaterialTheme.typography.titleMedium)
        Text(
            stringResource(R.string.notes_how),
            style = MaterialTheme.typography.bodySmall,
            color = Honey.muted,
        )
        val notes = state.notes
        when {
            notes == null -> {
                // Read for the first time; once that failed, the problem below says why.
                if (state.problem == null) {
                    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                }
            }

            notes.isEmpty() -> {
                Text(stringResource(R.string.notes_none), color = Honey.muted)
            }

            else -> {
                val copied = rememberCopy()
                LazyColumn(Modifier.weight(1f, fill = false)) {
                    itemsIndexed(notes) { index, note ->
                        NoteRow(note, state.busy, onSend = { actions.send(index) }, onCopy = { copied(note.text) }) {
                            actions.remove(index)
                        }
                    }
                }
            }
        }
        state.problem?.let { Text(problemText(it), color = MaterialTheme.colorScheme.error) }
        // A machine too old for the notepad takes no note either.
        if (state.problem != Problem.TooOld) NewNote(state.busy, draft, actions::add)
    }
}

/** The field for a new note, and its button. */
@Composable
private fun NewNote(
    busy: Boolean,
    draft: TextFieldState,
    onAdd: () -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(
            state = draft,
            label = { Text(stringResource(R.string.notes_field)) },
            lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = FIELD_LINES),
            modifier = Modifier.weight(1f),
        )
        TextButton(onClick = onAdd, enabled = !busy && draft.text.isNotBlank()) {
            Text(stringResource(R.string.notes_add))
        }
    }
}

/** A note: its text, struck through once handed over, and what can be done with it. */
@Composable
private fun NoteRow(
    note: PaneNote,
    busy: Boolean,
    onSend: () -> Unit,
    onCopy: () -> Unit,
    onRemove: () -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            note.text,
            color = if (note.sent) Honey.muted else Honey.text,
            textDecoration = if (note.sent) TextDecoration.LineThrough else null,
            modifier = Modifier.weight(1f).padding(vertical = 8.dp),
        )
        if (!note.sent) {
            IconButton(onClick = onSend, enabled = !busy) {
                Icon(painterResource(R.drawable.ic_send), contentDescription = stringResource(R.string.notes_send))
            }
        }
        IconButton(onClick = onCopy) {
            Icon(painterResource(R.drawable.ic_copy), contentDescription = stringResource(R.string.notes_copy))
        }
        IconButton(onClick = onRemove, enabled = !busy) {
            Icon(painterResource(R.drawable.ic_remove), contentDescription = stringResource(R.string.notes_remove))
        }
    }
}

/** Puts a note's text on the phone's clipboard. */
@Composable
private fun rememberCopy(): (String) -> Unit {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    return { text -> scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("imkr note", text))) } }
}

private const val FIELD_LINES = 4
