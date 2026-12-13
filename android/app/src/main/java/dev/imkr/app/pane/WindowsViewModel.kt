package dev.imkr.app.pane

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Look
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import dev.imkr.app.core.states
import dev.imkr.app.sessions.waitingAfter
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneSplit
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.State
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

/**
 * The session a pane belongs to, its windows and their panes, for the window
 * tabs and the layout over the pane. Known at once from the machine's last
 * answer ([seen], which the session list keeps too), then watched live
 * while the screen collects [session] (asked every [pollEvery] of a machine
 * too old for that); a failed look keeps what was known (the pane's own
 * reading says what is wrong). The same answers say which other sessions
 * wait for the person ([waiting]). It splits and
 * closes from the pane screen, and asks again at once after each.
 */
class WindowsViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val host: String?,
    private val name: String,
    private val seen: MutableStateFlow<State?>,
    pollEvery: Duration = 5.seconds,
) : ViewModel(client) {
    private val changes = MutableStateFlow(Changes())

    /** A split or a close on its way, the last one's problem, and what it came to. */
    val change: StateFlow<Changes> = changes.asStateFlow()

    private val looking =
        client.states(io, pollEvery, nudges = Channel()).map { look ->
            ((look as? Look.Answered)?.answer as? Answer.Ok)?.let { seen.value = it.value }
        }

    /** The machine's latest answer, while the screen looks: one watch for the tabs and the waiting sessions. */
    private val known: StateFlow<State?> =
        combine(seen, looking) { state, _ -> state }
            .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), seen.value)

    val session: StateFlow<Session?> =
        known
            .map { it?.let(::find) }
            .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), seen.value?.let(::find))

    /** The other sessions that wait for the person, the next one to go to first ([waitingAfter]). */
    val waiting: StateFlow<List<Session>> =
        known
            .map { state -> state?.let { waitingAfter(it, host, name) }.orEmpty() }
            .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), waitingNow())

    /** A shell beside or below [pane], or in a new window; [change] says which pane it is. */
    fun split(
        pane: ULong,
        how: PaneSplit,
    ) = changing { client.split(host, name, pane, how).let { Changed.Split(it.pane) } }

    /**
     * Closes [what] while [shown] is on screen; [change] says which pane to
     * show instead, none once the session is closed (or nothing is left).
     */
    fun shut(
        what: CloseTarget,
        shown: ULong,
    ) {
        val panes = session.value?.panes.orEmpty()
        val gone: (Pane) -> Boolean =
            when (what) {
                is CloseTarget.Pane -> { p -> p.id == what.pane }
                is CloseTarget.Window -> { p -> p.window == what.window }
                CloseTarget.Session -> { _ -> true }
            }
        val window = panes.firstOrNull { it.id == shown }?.window
        val left = panes.filterNot(gone)
        // The pane on screen if it stays, else another of its window, else any.
        val next = left.firstOrNull { it.id == shown } ?: left.firstOrNull { it.window == window } ?: left.firstOrNull()
        changing {
            client.shut(host, name, what)
            Changed.Shut(next)
        }
    }

    /** The screen followed what [change] came to. */
    fun followed() {
        changes.update { it.copy(done = null) }
    }

    private fun changing(call: () -> Changed) {
        if (changes.value.changing) return
        changes.value = Changes(changing = true)
        viewModelScope.launch {
            val answer = withContext(io) { asking(call) }
            // The tabs and the session list show it at once.
            (withContext(io) { asking { client.state() } } as? Answer.Ok)?.let { seen.value = it.value }
            changes.value =
                when (answer) {
                    is Answer.Ok -> Changes(done = answer.value)
                    is Answer.Err -> Changes(problem = answer.problem)
                }
        }
    }

    private fun waitingNow(): List<Session> = seen.value?.let { waitingAfter(it, host, name) }.orEmpty()

    private fun find(state: State): Session? =
        state.machines
            .asSequence()
            .flatMap { it.sessions }
            .firstOrNull { it.host == host && it.name == name }

    private companion object {
        /** Watching stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}

/** What a split or close from the pane screen came to, for the screen to follow. */
sealed interface Changed {
    /** A new [pane], to show. */
    data class Split(
        val pane: ULong,
    ) : Changed

    /** Closed: [next] to show instead, `null` back to the sessions. */
    data class Shut(
        val next: Pane?,
    ) : Changed
}

/** [changing] while a split or close is asked; its [problem], or what it is [done] with. */
data class Changes(
    val changing: Boolean = false,
    val problem: Problem? = null,
    val done: Changed? = null,
)
