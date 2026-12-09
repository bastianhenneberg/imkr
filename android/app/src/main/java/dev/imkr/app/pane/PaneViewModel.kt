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
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.imkr_mobile.PaneKey
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

data class PaneUiState(
    /** The pane's text, bottom line last; `null` until it was read once. */
    val text: String? = null,
    /** The latest read failed: [text] may be old, or there is none. */
    val readProblem: Problem? = null,
    /** Something is being typed into the pane. */
    val sending: Boolean = false,
    /** The latest send or key failed; the draft is kept. */
    val sendProblem: Problem? = null,
    /** The machine does not know this device any more. */
    val unpaired: Boolean = false,
)

/**
 * One pane of a session: reads its text every [pollEvery] while the screen
 * collects [state], and at once after typing; types the [draft] or a key.
 */
class PaneViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val at: PaneAddress,
    pollEvery: Duration = 2.seconds,
) : ViewModel(client) {
    /** What is about to be typed. */
    val draft = TextFieldState()

    private val rereads = Channel<Unit>(Channel.CONFLATED)
    private val typing = MutableStateFlow(Typing())
    private var last = Reading()

    private val reading =
        flow {
            while (!last.unpaired) {
                last = read(last)
                emit(last)
                if (last.unpaired) return@flow
                withTimeoutOrNull(pollEvery) { rereads.receive() }
            }
            emit(last)
        }

    val state: StateFlow<PaneUiState> =
        combine(reading, typing) { read, typed ->
            PaneUiState(
                text = read.text,
                readProblem = read.problem,
                sending = typed.sending,
                sendProblem = typed.problem,
                unpaired = read.unpaired || typed.unpaired,
            )
        }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), PaneUiState())

    /** Types the draft, followed by Enter if [enter]. */
    fun send(enter: Boolean) {
        val text = draft.text.toString()
        if (text.isEmpty()) return
        type(
            call = { client.send(at.host, at.session, at.pane, text, enter) },
            // Not what was typed meanwhile.
            done = { if (draft.text.toString() == text) draft.clearText() },
        )
    }

    fun key(key: PaneKey) {
        type(call = { client.keys(at.host, at.session, at.pane, listOf(key)) }, done = {})
    }

    /** One thing typed at a time: a second tap while the first is under way is dropped. */
    private fun type(
        call: () -> Unit,
        done: () -> Unit,
    ) {
        if (typing.value.sending) return
        typing.value = Typing(sending = true)
        viewModelScope.launch {
            val answer = withContext(io) { asking(call) }
            typing.value =
                when (answer) {
                    is Answer.Ok -> {
                        done()
                        Typing()
                    }

                    is Answer.Err -> {
                        when (answer.problem) {
                            Problem.NotPaired -> Typing(unpaired = true)
                            else -> Typing(problem = answer.problem)
                        }
                    }
                }
            rereads.trySend(Unit)
        }
    }

    private suspend fun read(before: Reading): Reading =
        when (val answer = withContext(io) { asking { client.read(at.host, at.session, at.pane) } }) {
            is Answer.Ok -> {
                Reading(text = withoutBlankEnd(answer.value))
            }

            is Answer.Err -> {
                if (answer.problem ==
                    Problem.NotPaired
                ) {
                    before.copy(unpaired = true)
                } else {
                    before.copy(problem = answer.problem)
                }
            }
        }

    private data class Reading(
        val text: String? = null,
        val problem: Problem? = null,
        val unpaired: Boolean = false,
    )

    private data class Typing(
        val sending: Boolean = false,
        val problem: Problem? = null,
        val unpaired: Boolean = false,
    )

    private companion object {
        /** Reading stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}

/** A screen's empty rows below the last line that says something. */
private fun withoutBlankEnd(text: String): String = text.lines().dropLastWhile { it.isBlank() }.joinToString("\n")
