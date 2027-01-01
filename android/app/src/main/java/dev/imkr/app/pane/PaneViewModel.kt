package dev.imkr.app.pane

import android.os.Bundle
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import dev.imkr.app.talk.PaneTalk
import dev.imkr.app.talk.TalkChoice
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.ProducerScope
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneLink
import uniffi.imkr_mobile.PaneScreen
import uniffi.imkr_mobile.PaneSpan
import uniffi.imkr_mobile.PaneUpdate
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds

data class PaneUiState(
    /** The pane's text, bottom line last; `null` until it was read once. */
    val text: String? = null,
    /** How parts of [text] look: colours, bold, italic, underlined. */
    val spans: List<PaneSpan> = emptyList(),
    /** Where the program's cursor is in [text]; `null` while it hides it, or the machine is too old to say. */
    val cursor: PaneCursor? = null,
    /** The line of [text] the pane's screen begins at, the history above; `null` when the machine is too old to say. */
    val screenTop: Int? = null,
    /** The cells of [text] that are not one char one column ([PaneCells]): drawn into their columns. */
    val cells: List<PaneCells> = emptyList(),
    /** The links in [text] ([PaneLink]): a tap on one offers to open or copy it. */
    val links: List<PaneLink> = emptyList(),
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
    /** The microphone in the input: shown or not, recording, and what to say. */
    val dictation: DictationUi = DictationUi(),
    /** Wheel notches the pane's program scrolled back from its end for this phone. */
    val scrolledBack: Int = 0,
    /** The latest turn of the wheel failed: the machine is too old, or out of reach. */
    val scrollProblem: Problem? = null,
    /** The conversation shows instead of the terminal ([TalkChoice]). */
    val talk: Boolean = false,
    /** Keys and the draft can go to the pane; not from the conversation while the agent waits in a dialog. */
    val typing: Boolean = true,
)

/**
 * What a pane uses of the phone itself: the stored "phone size" choice
 * ([sizes]), the [microphone], recording at most [dictationBytes],
 * where Android keeps the screen's state while it ends the app in the
 * background ([saved]), the [drafts] of the panes left, and which panes
 * show the conversation instead of the terminal ([talks]).
 */
class OnThePhone(
    val sizes: PhoneSizeStore,
    val microphone: Microphone,
    val dictationBytes: Int,
    val saved: SavedStateHandle,
    val drafts: Drafts,
    val talks: TalkChoice,
)

/**
 * One pane of a session: while the screen collects [state] it watches the
 * pane live through [client]'s watch (each change as it happens, at most about ten
 * a second); a machine too old for that is read every [pollEvery] and at
 * once after typing. Types the [draft] or a key.
 *
 * With "Phone size" on, every read asks the machine to give the pane the
 * size the screen [fit]s, for a while: reading again keeps it. When reading
 * stops (the screen is left, the app went to the background) the pane gets
 * its own size back at once; should the phone vanish without a word, the
 * machine gives it back when that while is over. [leaving] runs this last
 * call after the screen is gone, and closes [client] after it.
 *
 * When the machine turns speech into text, [dictation] records from the
 * [phone]'s microphone while its button is held and puts the text into the draft.
 * The draft is kept in the phone's saved state: when Android ends the app in
 * the background (the screen locked mid-dictation, a call), it is there again
 * when the pane comes back. So it is when the pane was left and is opened
 * again: what was written and not sent stays with its pane.
 *
 * While the conversation shows ([view]) the terminal is not watched: the pane
 * has its own size back. Typing goes on as before.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PaneViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val at: PaneAddress,
    phone: OnThePhone,
    private val leaving: CoroutineScope,
    pollEvery: Duration = 2.seconds,
) : ViewModel() {
    /** What is about to be typed. */
    val draft =
        TextFieldState(
            phone.saved
                .get<Bundle>(DRAFT)
                ?.getString(DRAFT)
                ?: phone.drafts.of(at),
        )

    /** Dictating into [draft]. */
    val dictation = Dictation(viewModelScope, io, client, phone.microphone, draft, phone.dictationBytes)

    /** Keeps [draft] for when the pane is opened again. */
    private val unsent = Unsent(phone.drafts, at, draft)

    init {
        // Read when Android saves the screen's state, not on every key.
        phone.saved.setSavedStateProvider(DRAFT) {
            unsent.keep()
            Bundle().apply { putString(DRAFT, draft.text.toString()) }
        }
    }

    private val sizes = phone.sizes

    /** Something was typed: read again now (when reading, not watching). */
    private val rereads = Channel<Unit>(Channel.CONFLATED)

    /** Another size to show the pane at: watch or read again with it now. */
    private val refits = Channel<Unit>(Channel.CONFLATED)

    /** Types what the keyboard gives straight into the pane, in its order; a failure says why. */
    val typist =
        Typist(viewModelScope, typed = { rereads.trySend(Unit) }, noDialog = { noDialog }) { run, noDialog ->
            val answer =
                withContext(io) {
                    asking {
                        when (run) {
                            is Typed.Text -> client.send(at.host, at.session, at.pane, run.text, false, noDialog)
                            is Typed.Keys -> client.keys(at.host, at.session, at.pane, run.keys, noDialog)
                        }
                    }
                }
            typing.value =
                when (answer) {
                    is Answer.Ok -> if (typing.value.problem != null) Typing() else typing.value
                    is Answer.Err -> failed(answer.problem)
                }
            answer is Answer.Ok
        }

    /** The machine can watch a pane; false once it said it is too old. */
    private var live = true
    private val typing = MutableStateFlow(Typing())
    private var last = Reading()

    private val phoneSize = MutableStateFlow(sizes.load())

    /** The terminal, or the conversation in its place. */
    val view = PaneTalk(phone.talks, at)

    /** The wheel over the pane, for a program that scrolls its own text. */
    val wheel =
        Wheel(viewModelScope) { lines ->
            withContext(io) { asking { client.scroll(at.host, at.session, at.pane, lines) } }
        }

    /** The size the screen fits, once it was measured. */
    private var measured: PaneFit? = null

    /** The last read gave the pane this phone's size: it must be given back. */
    private var held = false

    /** The screen is gone: nothing more goes to [client] but from [onCleared]. */
    private var cleared = false

    /** The calls that outlive the screen, one after the other: a release, then the close. */
    private var outliving: Job? = null

    private val reading =
        channelFlow {
            try {
                while (!last.unpaired) {
                    if (live) {
                        // Watching ended for another size: again at once; failed: after a while
                        // (a new size tries at once); the machine too old: read at once.
                        if (!watch() && live) withTimeoutOrNull(pollEvery) { refits.receive() }
                    } else {
                        last = read(last)
                        send(last)
                        if (last.unpaired) break
                        withTimeoutOrNull(pollEvery) {
                            select {
                                rereads.onReceive { }
                                refits.onReceive { }
                            }
                        }
                    }
                }
                send(last)
            } finally {
                // Not looked at any more: the pane need not wait for the lease.
                if (!cleared) release()
            }
        }

    /** What the terminal shows; while the conversation is there instead, what it showed last. */
    private val terminal =
        view.talking.flatMapLatest { talk -> if (talk) flowOf(last to true) else reading.map { it to false } }

    val state: StateFlow<PaneUiState> =
        combine(terminal, typing, phoneSize, dictation.state, wheel.state) { terminal, typed, phone, spoken, wheel ->
            val (read, talk) = terminal
            PaneUiState(
                text = read.text,
                spans = read.spans,
                cursor = read.cursor,
                screenTop = read.screenTop,
                cells = read.cells,
                links = read.links,
                readProblem = read.problem,
                sending = typed.sending,
                sendProblem = typed.problem,
                unpaired = read.unpaired || typed.unpaired || spoken.problem == Problem.NotPaired,
                phoneSize = phone,
                dictation = spoken,
                scrolledBack = wheel.back,
                scrollProblem = wheel.problem,
                talk = talk,
            )
        }.stateIn(
            viewModelScope,
            SharingStarted.WhileSubscribed(STOP_AFTER_MS),
            PaneUiState(phoneSize = phoneSize.value, talk = view.talking.value),
        )

    /** The screen fits [fit] now: turned, or the keyboard came or went. */
    fun fit(fit: PaneFit) {
        if (fit == measured) return
        measured = fit
        if (phoneSize.value) refits.trySend(Unit)
    }

    /** "Phone size" on or off, kept for the next pane; off gives the pane its own size back. */
    fun phoneSize(on: Boolean) {
        if (on == phoneSize.value) return
        phoneSize.value = on
        sizes.save(on)
        if (!on) release()
        refits.trySend(Unit)
    }

    /** Types the draft, followed by Enter if [enter]. */
    fun send(enter: Boolean) {
        val text = draft.text.toString()
        if (text.isEmpty()) return
        val noDialog = noDialog
        type(
            call = {
                client.send(at.host, at.session, at.pane, text, enter, noDialog)
                // Here and not in `done`, which does not run once the pane was left.
                unsent.arrived(text)
            },
            // Not what was typed meanwhile.
            done = {
                if (draft.text.toString() == text) draft.clearText()
                unsent.cleared()
            },
        )
    }

    fun key(key: PaneKey) {
        val noDialog = noDialog
        type(call = { client.keys(at.host, at.session, at.pane, listOf(key), noDialog) }, done = {})
    }

    /**
     * What is typed now comes from the conversation, which does not show a dialog of the agent: the
     * machine refuses it while there is one. Looked at when it is typed, as the view may change before it goes.
     */
    private val noDialog get() = view.talking.value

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
                        failed(answer.problem)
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
        unsent.keep()
        release()
        cleared = true
        later { client.close() }
    }

    /**
     * Watches the pane until a new size asks to watch again (true), or it
     * ended: stopped, failed (said in [last]), or the machine is too old,
     * which turns to reading from then on.
     */
    private suspend fun ProducerScope<Reading>.watch(): Boolean {
        val fit = measured.takeIf { phoneSize.value }
        val watch = client.watch(at.host, at.session, at.pane, fit)
        // Asked for even when nothing comes: the machine may have taken it.
        held = held || fit != null
        var refitted = false
        try {
            coroutineScope {
                // A new size, or the screen gone: `stop` ends a `next` that waits.
                val stopping =
                    launch {
                        try {
                            refits.receive()
                            // A keyboard opens and folds away in steps: watch again
                            // once, when the size rests, not at every step.
                            while (withTimeoutOrNull(SETTLE) { refits.receive() } != null) continue
                            refitted = true
                        } finally {
                            watch.stop()
                        }
                    }
                withContext(io) {
                    do {
                        val more = take(asking { watch.next() })
                    } while (more)
                }
                stopping.cancel()
            }
        } finally {
            withContext(NonCancellable + io) { watch.close() }
        }
        return refitted
    }

    /** Shows what watching gave; false when watching is over. */
    private suspend fun ProducerScope<Reading>.take(answer: Answer<PaneUpdate?>): Boolean {
        val more = answer is Answer.Ok && answer.value != null
        when (answer) {
            is Answer.Ok -> {
                last =
                    when (val update = answer.value) {
                        null -> {
                            last
                        }

                        is PaneUpdate.Screen -> {
                            val screen = update.screen
                            screen.reading()
                        }

                        // What /api/read says for the same: the machine's words.
                        is PaneUpdate.Problem -> {
                            last.copy(problem = Problem.Server(CONFLICT, update.detail))
                        }
                    }
            }

            is Answer.Err -> {
                when (val problem = answer.problem) {
                    Problem.NotPaired -> last = last.copy(unpaired = true)
                    is Problem.Server if problem.status == TOO_OLD -> live = false
                    else -> last = last.copy(problem = problem)
                }
            }
        }
        if (more || answer is Answer.Err) send(last)
        return more
    }

    private suspend fun read(before: Reading): Reading {
        val fit = measured.takeIf { phoneSize.value }
        val answer = withContext(io) { asking { client.read(at.host, at.session, at.pane, fit) } }
        // Asked for even when the answer did not come: the machine may have taken it.
        held = held || fit != null
        return when (answer) {
            is Answer.Ok -> {
                val screen = answer.value
                screen.reading()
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
        val cursor: PaneCursor? = null,
        val screenTop: Int? = null,
        val cells: List<PaneCells> = emptyList(),
        val links: List<PaneLink> = emptyList(),
        val problem: Problem? = null,
        val unpaired: Boolean = false,
    )

    private data class Typing(
        val sending: Boolean = false,
        val problem: Problem? = null,
        val unpaired: Boolean = false,
    )

    private companion object {
        /** The draft's key in the saved state. */
        const val DRAFT = "draft"

        fun PaneScreen.reading(): Reading {
            val said = withoutBlankEnd(text, cursor)
            return Reading(said, spans, cursor, screenTop?.toInt(), cells, links)
        }

        fun failed(problem: Problem) =
            when (problem) {
                Problem.NotPaired -> Typing(unpaired = true)
                else -> Typing(problem = problem)
            }

        /** A machine without /api/watch answers it with Not Found. */
        const val TOO_OLD = 404

        /** The status /api/read answers a pane it cannot read with. */
        const val CONFLICT = 409

        /** A new size is watched with once it stayed this long. */
        val SETTLE = 250.milliseconds

        /** Reading stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}

/**
 * [text] without a screen's empty rows below the last line that says
 * something, but for those down to the [cursor]'s: where typing shows stays.
 */
internal fun withoutBlankEnd(
    text: String,
    cursor: PaneCursor?,
): String {
    val said = text.lines().dropLastWhile { it.isBlank() }.joinToString("\n")
    val cursorLineEnd =
        cursor?.let {
            val end = text.indexOf('\n', it.offset.toInt().coerceIn(0, text.length))
            if (end < 0) text.length else end
        } ?: 0
    return if (cursorLineEnd > said.length) text.substring(0, cursorLineEnd) else said
}
