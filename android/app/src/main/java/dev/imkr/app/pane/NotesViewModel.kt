package dev.imkr.app.pane

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.NotepadEdit
import uniffi.imkr_mobile.PaneNote

data class NotesUiState(
    /** The notepad as last read; `null` until it was read once. */
    val notes: List<PaneNote>? = null,
    /** A read or an edit is on its way. */
    val busy: Boolean = false,
    /** The latest read or edit failed; what was typed is kept. */
    val problem: Problem? = null,
    /** The machine does not know this device any more. */
    val unpaired: Boolean = false,
) {
    /** The notes not handed to the agent yet: the number on the button. */
    val open: Int? get() = notes?.count { !it.sent }
}

/**
 * The notepad of the pane [at], the one `Ctrl+B t` shows at the computer:
 * read when the pane opens, a note added from the [draft], one handed to the
 * agent (typed in once it is idle, never into a question) or removed. A note
 * is named by its place and its text: when the notepad changed at the
 * computer in between, the machine refuses and the notepad is read again.
 */
class NotesViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val at: PaneAddress,
) : ViewModel() {
    private val shown = MutableStateFlow(NotesUiState())
    val state: StateFlow<NotesUiState> = shown.asStateFlow()

    /** The note being written; kept when adding it fails. */
    val draft = TextFieldState()

    init {
        refresh()
    }

    /** Reads the notepad again. */
    fun refresh() = edit(null)

    /**
     * The machine counted [waiting] notes on the pane (its session list):
     * when that is not what this notepad knows, a note came or went at the
     * computer, and the notepad is read again.
     */
    fun counted(waiting: Int) {
        val now = shown.value
        if (now.notes != null && !now.busy && waiting != now.open) refresh()
    }

    /** Adds the draft as a note. */
    fun add() {
        val text = draft.text.toString().trim()
        if (text.isEmpty()) return
        edit(NotepadEdit.Add(text)) { draft.clearText() }
    }

    /** Hands note [index] to the agent. */
    fun send(index: Int) = named(index) { i, text -> NotepadEdit.Send(i, text) }

    /** Removes note [index]. */
    fun remove(index: Int) = named(index) { i, text -> NotepadEdit.Remove(i, text) }

    private fun named(
        index: Int,
        edit: (UInt, String) -> NotepadEdit,
    ) {
        val note = shown.value.notes?.getOrNull(index) ?: return
        edit(edit(index.toUInt(), note.text))
    }

    /** Sends [change] (none only reads), then [done] if it was taken. A refusal reads the notepad again. */
    private fun edit(
        change: NotepadEdit?,
        done: () -> Unit = {},
    ) {
        if (change != null && shown.value.busy) return
        shown.update { it.copy(busy = true) }
        viewModelScope.launch {
            val answer = withContext(io) { asking { client.notepad(at.host, at.session, at.pane, change) } }
            when (answer) {
                is Answer.Ok -> {
                    done()
                    shown.update { it.copy(notes = answer.value, busy = false, problem = null) }
                }

                is Answer.Err -> {
                    shown.update {
                        it.copy(busy = false, problem = answer.problem, unpaired = answer.problem == Problem.NotPaired)
                    }
                    // Refused because the notepad changed at the computer: show it as it is now.
                    if (change != null && answer.problem is Problem.Server) reread()
                }
            }
        }
    }

    /** Reads the notepad again after a refusal, keeping what the refusal said. */
    private suspend fun reread() {
        val read = withContext(io) { asking { client.notepad(at.host, at.session, at.pane, null) } }
        if (read is Answer.Ok) shown.update { it.copy(notes = read.value) }
    }

    override fun onCleared() {
        client.close()
    }
}
