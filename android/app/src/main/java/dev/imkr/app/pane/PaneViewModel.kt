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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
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
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneSpan
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

data class PaneUiState(
    /** The pane's text, bottom line last; `null` until it was read once. */
    val text: String? = null,
    /** How parts of [text] look: colours, bold, italic, underlined. */
    val spans: List<PaneSpan> = emptyList(),
    /** The latest read failed: [text] may be old, or there is none. */
    val readProblem: Problem? = null,
    /** Something is being typed into the pane. */
    val sending: Boolean = false,
    /** The latest send or key failed; the draft is kept. */
    val sendProblem: Problem? = null,
    /** The machine does not know this device any more. */
    val unpaired: Boolean = false,
    /** The pane takes the phone's size ("Phone size"), see [PhoneSizeStore]. */
    val phoneSize: Boolean = true,
)

/**
 * One pane of a session: reads its text every [pollEvery] while the screen
 * collects [state], and at once after typing; types the [draft] or a key.
 *
 * With "Phone size" on, every read asks the machine to give the pane the
 * size the screen [fit]s, for a while: reading again keeps it. When reading
 * stops (the screen is left, the app went to the background) the pane gets
 * its own size back at once; should the phone vanish without a word, the
 * machine gives it back when that while is over. [leaving] runs this last
 * call after the screen is gone, and closes [client] after it.
 */
class PaneViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val at: PaneAddress,
    private val sizes: PhoneSizeStore,
    private val leaving: CoroutineScope,
    pollEvery: Duration = 2.seconds,
) : ViewModel() {
    /** What is about to be typed. */
    val draft = TextFieldState()

    private val rereads = Channel<Unit>(Channel.CONFLATED)
    private val typing = MutableStateFlow(Typing())
    private var last = Reading()

    private val phoneSize = MutableStateFlow(sizes.load())

    /** The size the screen fits, once it was measured. */
    private var measured: PaneFit? = null

    /** The last read gave the pane this phone's size: it must be given back. */
    private var held = false

    /** The screen is gone: nothing more goes to [client] but from [onCleared]. */
    private var cleared = false

    /** The calls that outlive the screen, one after the other: a release, then the close. */
    private var outliving: Job? = null

    private val reading =
        flow {
            try {
                while (!last.unpaired) {
                    last = read(last)
                    emit(last)
                    if (last.unpaired) return@flow
                    withTimeoutOrNull(pollEvery) { rereads.receive() }
                }
                emit(last)
            } finally {
                // Not looked at any more: the pane need not wait for the lease.
                if (!cleared) release()
            }
        }

    val state: StateFlow<PaneUiState> =
        combine(reading, typing, phoneSize) { read, typed, phone ->
            PaneUiState(
                text = read.text,
                spans = read.spans,
                readProblem = read.problem,
                sending = typed.sending,
                sendProblem = typed.problem,
                unpaired = read.unpaired || typed.unpaired,
                phoneSize = phone,
            )
        }.stateIn(
            viewModelScope,
            SharingStarted.WhileSubscribed(STOP_AFTER_MS),
            PaneUiState(phoneSize = phoneSize.value),
        )

    /** The screen fits [fit] now: turned, or the keyboard came or went. */
    fun fit(fit: PaneFit) {
        if (fit == measured) return
        measured = fit
        if (phoneSize.value) rereads.trySend(Unit)
    }

    /** "Phone size" on or off, kept for the next pane; off gives the pane its own size back. */
    fun phoneSize(on: Boolean) {
        if (on == phoneSize.value) return
        phoneSize.value = on
        sizes.save(on)
        if (!on) release()
        rereads.trySend(Unit)
    }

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

    /** Gives the pane its own size back, if this phone gave it its size; after the screen is gone too. */
    private fun release() {
        if (!held) return
        held = false
        later { client.release(at.host, at.session, at.pane) }
    }

    /** Runs [call] off the screen's life, after what runs there already; its failure changes nothing shown. */
    private fun later(call: () -> Unit) {
        val before = outliving
        outliving =
            leaving.launch(io) {
                before?.join()
                asking(call)
            }
    }

    override fun onCleared() {
        release()
        cleared = true
        later { client.close() }
    }

    private suspend fun read(before: Reading): Reading {
        val fit = measured.takeIf { phoneSize.value }
        val answer = withContext(io) { asking { client.read(at.host, at.session, at.pane, fit) } }
        // Asked for even when the answer did not come: the machine may have taken it.
        held = held || fit != null
        return when (answer) {
            is Answer.Ok -> {
                Reading(text = withoutBlankEnd(answer.value.text), spans = answer.value.spans)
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
    }

    private data class Reading(
        val text: String? = null,
        val spans: List<PaneSpan> = emptyList(),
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
