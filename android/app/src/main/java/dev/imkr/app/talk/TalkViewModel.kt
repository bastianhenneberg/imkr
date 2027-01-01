package dev.imkr.app.talk

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.TalkFeed
import dev.imkr.app.core.asking
import dev.imkr.app.pane.PaneAddress
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkUpdate
import uniffi.imkr_mobile.TalkWhole
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

data class TalkUiState(
    /** What was said; `null` until it came once. */
    val talk: Talk? = null,
    /** It is not up to date, and why. */
    val problem: Problem? = null,
    /** The machine's imkr cannot tell a conversation: only the terminal shows it. */
    val tooOld: Boolean = false,
    /** What came before the first row is on its way. */
    val loadingOlder: Boolean = false,
    /** What was said before could not be had. */
    val olderProblem: Problem? = null,
    /** The machine does not know this device any more. */
    val unpaired: Boolean = false,
    /** A row or step opened to see all of it. */
    val opened: Opened? = null,
    /** [talk] is what the agent shows now, as far as is known. */
    val live: Boolean = false,
) {
    /**
     * Whether keys may go to the pane from here, where its screen is not seen: not into a dialog, which
     * only the terminal shows, and not while it is not known whether there is one.
     */
    val typing: Boolean get() = live && talk?.waits == false
}

/** The agent waits for the person. */
internal val Talk.waits: Boolean get() = asks != null || state == AgentState.BLOCKED

/** A row or step asked for whole: on its way until [whole] or [problem] is there. */
data class Opened(
    val order: ULong,
    val whole: TalkWhole? = null,
    val problem: Problem? = null,
)

/**
 * The conversation in the pane [at], followed live while the screen collects
 * [state]. What was read stays when the connection is lost or the screen
 * left; it goes on from there.
 */
class TalkViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val at: PaneAddress,
    private val retryEvery: Duration = 2.seconds,
) : ViewModel(client) {
    private val feed: TalkFeed = client.watchTalk(at.host, at.session, at.pane)
    private val shown = MutableStateFlow(TalkUiState())
    private var opening: Job? = null

    /** Follows the conversation as long as somebody looks; gives nothing itself. */
    private val following =
        flow {
            emit(Unit)
            follow()
        }

    val state: StateFlow<TalkUiState> =
        combine(shown, following) { now, _ -> now }
            .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), shown.value)

    /** Gets what was said before the first row. */
    fun older() {
        val now = shown.value
        if (now.loadingOlder || now.talk?.older != true) return
        shown.update { it.copy(loadingOlder = true, olderProblem = null) }
        viewModelScope.launch {
            when (val answer = withContext(io) { asking { feed.older() } }) {
                is Answer.Ok -> shown.update { it.with(answer.value).copy(loadingOlder = false) }
                is Answer.Err -> shown.update { it.copy(loadingOlder = false, olderProblem = answer.problem) }
            }
        }
    }

    /** Asks for all of the row or step at [order]. */
    fun open(order: ULong) {
        opening?.cancel()
        shown.update { it.copy(opened = Opened(order)) }
        opening =
            viewModelScope.launch {
                val answer = withContext(io) { asking { client.talkEntry(at.host, at.session, at.pane, order) } }
                val opened =
                    when (answer) {
                        is Answer.Ok -> Opened(order, whole = answer.value)
                        is Answer.Err -> Opened(order, problem = answer.problem)
                    }
                shown.update { it.copy(opened = opened) }
            }
    }

    /** The opened row or step is put away. */
    fun shut() {
        opening?.cancel()
        shown.update { it.copy(opened = null) }
    }

    override fun onCleared() {
        feed.close()
    }

    private suspend fun follow() {
        // Another look: the machine may be updated since, and what was read can be old.
        shown.update { it.copy(tooOld = false, live = false) }
        while (!shown.value.tooOld && !shown.value.unpaired) {
            watch()
            delay(retryEvery)
        }
    }

    /** Shows what comes until the connection ends. */
    private suspend fun watch() {
        // Stopping a watch is for good: each look goes on from what was read.
        val watch = feed.goOn()
        try {
            coroutineScope {
                // Nobody looks any more: `stop` ends a `next` that waits.
                val stopping =
                    launch {
                        try {
                            awaitCancellation()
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
    }

    /** Shows what following gave; false when the connection is over. */
    private fun take(answer: Answer<TalkUpdate?>): Boolean {
        when (answer) {
            is Answer.Ok -> answer.value?.let { update -> shown.update { it.after(update) } }
            is Answer.Err -> shown.update { it.without(answer.problem) }
        }
        return answer is Answer.Ok && answer.value != null
    }

    private companion object {
        /** Following stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}

private fun TalkUiState.after(update: TalkUpdate): TalkUiState =
    when (update) {
        is TalkUpdate.Now -> with(update.talk).copy(problem = null, live = true)
        is TalkUpdate.Problem -> copy(problem = Problem.Server(CONFLICT, update.detail), live = false)
    }

/** The connection ended with [problem]. */
private fun TalkUiState.without(problem: Problem): TalkUiState =
    when {
        problem == Problem.NotPaired -> copy(unpaired = true, live = false)
        problem is Problem.Server && problem.status == TOO_OLD -> copy(tooOld = true, live = false)
        else -> copy(problem = problem, live = false)
    }

/**
 * With [talk], unless a newer one came first: older rows and changes come on
 * two threads. A row that did not change stays the same object, so that it is
 * not drawn again.
 */
private fun TalkUiState.with(talk: Talk): TalkUiState {
    val before = this.talk
    if (before != null && talk.number < before.number) return this
    val known = before?.rows.orEmpty().associateBy { it.id }
    val rows = talk.rows.map { row -> known[row.id]?.takeIf { it == row } ?: row }
    return copy(talk = talk.copy(rows = rows))
}

/** A machine without /api/conversation answers it with Not Found. */
private const val TOO_OLD = 404

/** The status a pane that cannot be read is answered with. */
private const val CONFLICT = 409
