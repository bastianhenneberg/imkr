package dev.imkr.app.answers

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
import uniffi.imkr_mobile.KeeperAnswer

data class AnswersUiState(
    /** The answers as last read, the newest first; `null` until they were read once. */
    val answers: List<KeeperAnswer>? = null,
    val reading: Boolean = false,
    /** The latest read failed: [answers] may be old, or there are none. */
    val readProblem: Problem? = null,
    /** The number of the answer shown whole, if one is. */
    val opened: UInt? = null,
    /** A reply is on its way. */
    val sending: Boolean = false,
    /** The reply reached the keeper. */
    val sent: Boolean = false,
    /** The latest reply did not arrive; the draft is kept. */
    val sendProblem: Problem? = null,
    /** The machine does not know this device any more. */
    val unpaired: Boolean = false,
) {
    /** The answer shown whole. */
    val answer: KeeperAnswer?
        get() = opened?.let { id -> answers?.firstOrNull { it.id == id } }
}

/**
 * What the keeper of [session] (on [host] behind the paired machine)
 * answered the person, apart from its bees' messages; one answer whole, and
 * the [draft] of a reply to exactly that one.
 */
class AnswersViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val host: String?,
    private val session: String,
) : ViewModel(client) {
    private val shown = MutableStateFlow(AnswersUiState())
    val state: StateFlow<AnswersUiState> = shown.asStateFlow()

    /** The reply being written; kept when sending fails. */
    val draft = TextFieldState()

    init {
        refresh()
    }

    /** Reads the answers again. */
    fun refresh() {
        shown.update { it.copy(reading = true) }
        viewModelScope.launch {
            val read = withContext(io) { asking { client.answers(host, session) } }
            shown.update {
                when (read) {
                    is Answer.Ok -> it.copy(answers = read.value, reading = false, readProblem = null)
                    is Answer.Err -> it.copy(reading = false, readProblem = read.problem, unpaired = read.problem.gone)
                }
            }
        }
    }

    /** Shows answer A[id] whole; a draft for another one is dropped. */
    fun open(id: UInt) {
        if (id != shown.value.opened) draft.clearText()
        shown.update { it.copy(opened = id, sent = false, sendProblem = null) }
    }

    fun close() {
        shown.update { it.copy(opened = null, sent = false, sendProblem = null) }
    }

    /** Sends the draft to the keeper as a reply to the answer shown. */
    fun reply() {
        val now = shown.value
        val id = now.answer?.id ?: return
        val text = draft.text.toString()
        if (text.isBlank() || now.sending) return
        shown.update { it.copy(sending = true, sent = false, sendProblem = null) }
        viewModelScope.launch {
            val sent = withContext(io) { asking { client.reply(host, session, id, text) } }
            // Another answer was opened meanwhile: its draft is not this one's.
            val still = shown.value.opened == id
            if (sent is Answer.Ok && still) draft.clearText()
            shown.update {
                when (sent) {
                    is Answer.Ok -> it.copy(sending = false, sent = still)
                    is Answer.Err -> it.copy(sending = false, sendProblem = sent.problem, unpaired = sent.problem.gone)
                }
            }
        }
    }
}

/** The machine does not know this device any more. */
private val Problem.gone: Boolean get() = this == Problem.NotPaired
