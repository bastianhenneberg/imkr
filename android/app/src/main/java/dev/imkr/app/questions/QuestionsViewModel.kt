package dev.imkr.app.questions

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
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
import uniffi.imkr_mobile.BoardQuestion
import uniffi.imkr_mobile.KeeperAnswer
import uniffi.imkr_mobile.SessionBoard

/** An entry of the board, by its number: F*n* or A*n*. */
sealed interface Entry {
    data class Question(
        val id: UInt,
    ) : Entry

    data class Reply(
        val id: UInt,
    ) : Entry
}

data class QuestionsUiState(
    /** The board as last read; `null` until it was read once. */
    val board: SessionBoard? = null,
    val reading: Boolean = false,
    /** The latest read failed: [board] may be old, or there is none. */
    val readProblem: Problem? = null,
    /** The entry the dialog shows, if one is open. */
    val opened: Entry? = null,
    /** An answer is on its way. */
    val sending: Boolean = false,
    /** The latest answer was refused or did not arrive; the draft is kept. */
    val sendProblem: Problem? = null,
    /** The machine does not know this device any more. */
    val unpaired: Boolean = false,
) {
    /** The question the dialog shows: open or answered. */
    val question: BoardQuestion?
        get() {
            val id = (opened as? Entry.Question)?.id ?: return null
            return board?.let { b -> (b.open + b.answered).firstOrNull { it.id == id } }
        }

    /** The keeper's answer the dialog shows. */
    val reply: KeeperAnswer?
        get() {
            val id = (opened as? Entry.Reply)?.id ?: return null
            return board?.answers?.firstOrNull { it.id == id }
        }
}

/**
 * The question board of [session] (on [host] behind the paired machine):
 * the keeper's open questions, the latest answers both ways, and one of
 * them whole in a dialog — [open] first, from a tapped notification. An open
 * question is answered with the [draft], word for word.
 */
class QuestionsViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val host: String?,
    private val session: String,
    open: UInt? = null,
) : ViewModel() {
    private val shown = MutableStateFlow(QuestionsUiState(opened = open?.let(Entry::Question)))
    val state: StateFlow<QuestionsUiState> = shown.asStateFlow()

    /** The answer being written; kept when sending fails. */
    val draft = TextFieldState()

    init {
        refresh()
    }

    /** Reads the board again. */
    fun refresh() {
        shown.update { it.copy(reading = true) }
        viewModelScope.launch {
            val read = withContext(io) { asking { client.questions(host, session) } }
            shown.update {
                when (read) {
                    is Answer.Ok -> it.copy(board = read.value, reading = false, readProblem = null)
                    is Answer.Err -> it.copy(reading = false, readProblem = read.problem, unpaired = read.problem.gone)
                }
            }
        }
    }

    fun open(entry: Entry) {
        if (entry != shown.value.opened) draft.clearText()
        shown.update { it.copy(opened = entry, sendProblem = null) }
    }

    /** Closes the dialog; the draft stays for the same question. */
    fun close() {
        shown.update { it.copy(opened = null, sendProblem = null) }
    }

    /** Puts the keeper's recommendation into the draft, to send or change. */
    fun recommend() {
        shown.value.question
            ?.recommend
            ?.let(draft::setTextAndPlaceCursorAtEnd)
    }

    /**
     * Answers the open question with the draft, word for word. Refused (it
     * was answered meanwhile), the draft stays and the board is read again,
     * so the dialog shows the answer that counts.
     */
    fun answer() {
        val question = shown.value.question ?: return
        val text = draft.text.toString()
        if (!question.open || text.isBlank() || shown.value.sending) return
        shown.update { it.copy(sending = true, sendProblem = null) }
        viewModelScope.launch {
            val sent = withContext(io) { asking { client.answerQuestion(host, session, question.id, text) } }
            when (sent) {
                is Answer.Ok -> {
                    draft.clearText()
                    shown.update { it.copy(sending = false, opened = null) }
                }

                is Answer.Err -> {
                    shown.update {
                        it.copy(sending = false, sendProblem = sent.problem, unpaired = sent.problem.gone)
                    }
                }
            }
            refresh()
        }
    }

    override fun onCleared() {
        client.close()
    }
}

/** The machine does not know this device any more. */
private val Problem.gone: Boolean get() = this == Problem.NotPaired
