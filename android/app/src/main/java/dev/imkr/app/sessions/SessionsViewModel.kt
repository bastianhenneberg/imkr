package dev.imkr.app.sessions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import dev.imkr.app.update.Release
import dev.imkr.app.update.updateFor
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.State
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

sealed interface SessionsUiState {
    data object Loading : SessionsUiState

    /**
     * What the machine showed last; [problem] if the latest look failed;
     * [folds] the groups opened or shut by hand, by [Folds] key; [update] the
     * machine's imkr release when it is newer than this app; [markProblem] if
     * marking a session "later at the computer" (or taking it off) failed,
     * [closeProblem] if closing one did.
     */
    data class Shown(
        val state: State,
        val update: Release? = null,
        val refreshing: Boolean = false,
        val problem: Problem? = null,
        val folds: Map<String, Boolean> = emptyMap(),
        val markProblem: Problem? = null,
        val closeProblem: Problem? = null,
    ) : SessionsUiState

    /** Nothing to show yet: the first look failed. */
    data class Failed(
        val problem: Problem,
        val retrying: Boolean = false,
    ) : SessionsUiState

    /** The machine does not know this device any more. */
    data object Unpaired : SessionsUiState
}

/**
 * The sessions of the paired machine and the machines it reaches. Asks
 * again every [pollEvery] while the screen is collecting [state] — not in
 * the background — and at once on [refresh]. [appVersion] is this app's
 * version, compared with the machine's imkr. Each answer is kept in [seen]
 * for the window tabs over a pane; what another screen saw there since (a
 * session started, a pane split) is shown at once.
 */
class SessionsViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val foldStore: FoldStore,
    private val appVersion: String,
    private val seen: MutableStateFlow<State?> = MutableStateFlow(null),
    pollEvery: Duration = 5.seconds,
) : ViewModel(client) {
    private val refreshes = Channel<Unit>(Channel.CONFLATED)
    private var last: SessionsUiState = SessionsUiState.Loading
    private val folds = MutableStateFlow(emptyMap<String, Boolean>())
    private val markProblem = MutableStateFlow<Problem?>(null)
    private val closeProblem = MutableStateFlow<Problem?>(null)

    init {
        viewModelScope.launch {
            val stored = withContext(io) { foldStore.load() }
            // Stored first, then what was folded while they loaded.
            folds.update { stored + it }
        }
    }

    val state: StateFlow<SessionsUiState> =
        flow {
            // Unpaired ends it: asking again cannot help.
            while (last != SessionsUiState.Unpaired) {
                last = look(last)
                emit(last)
                if (last == SessionsUiState.Unpaired) return@flow
                if (withTimeoutOrNull(pollEvery) { refreshes.receive() } != null) {
                    last = refreshing(last)
                    emit(last)
                }
            }
        }.combine(folds) { shown, folds -> if (shown is SessionsUiState.Shown) shown.copy(folds = folds) else shown }
            .combine(markProblem) { shown, problem ->
                if (shown is SessionsUiState.Shown) shown.copy(markProblem = problem) else shown
            }.combine(closeProblem) { shown, problem ->
                if (shown is SessionsUiState.Shown) shown.copy(closeProblem = problem) else shown
            }.combine(seen) { shown, latest ->
                // Every look here keeps its answer in [seen] too: it is the newest there is.
                if (shown is SessionsUiState.Shown && latest != null) shown.copy(state = latest) else shown
            }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), last)

    /** Pull to refresh, or retry after a failure. */
    fun refresh() {
        refreshes.trySend(Unit)
    }

    /**
     * Marks [session] (on [host] behind the machine) "later at the computer"
     * from this phone, or takes the mark off ([on] false); the list is read
     * again, so it shows what the machine now says.
     */
    fun later(
        host: String?,
        session: String,
        on: Boolean,
    ) {
        markProblem.value = null
        viewModelScope.launch {
            val marked = withContext(io) { asking { client.setLater(host, session, on) } }
            markProblem.value = (marked as? Answer.Err)?.problem
            refresh()
        }
    }

    /**
     * Closes [session] (on [host] behind the machine), ending every program
     * in it; the list is read again, so it is gone from it.
     */
    fun close(
        host: String?,
        session: String,
    ) {
        closeProblem.value = null
        viewModelScope.launch {
            val closed = withContext(io) { asking { client.shut(host, session, CloseTarget.Session) } }
            closeProblem.value = (closed as? Answer.Err)?.problem
            refresh()
        }
    }

    /** Opens or shuts the group [key], and keeps it so. */
    fun fold(
        key: String,
        open: Boolean,
    ) {
        folds.update { it + (key to open) }
        viewModelScope.launch { withContext(io) { foldStore.save(key, open) } }
    }

    private suspend fun look(before: SessionsUiState): SessionsUiState =
        when (val answer = withContext(io) { asking { client.state() } }) {
            is Answer.Ok -> {
                seen.value = answer.value
                SessionsUiState.Shown(answer.value, update = updateFor(appVersion, answer.value.version))
            }

            is Answer.Err -> {
                when {
                    answer.problem == Problem.NotPaired -> SessionsUiState.Unpaired
                    before is SessionsUiState.Shown -> before.copy(refreshing = false, problem = answer.problem)
                    else -> SessionsUiState.Failed(answer.problem)
                }
            }
        }

    private fun refreshing(now: SessionsUiState): SessionsUiState =
        when (now) {
            is SessionsUiState.Shown -> now.copy(refreshing = true)
            is SessionsUiState.Failed -> now.copy(retrying = true)
            else -> now
        }

    private companion object {
        /** Polling stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}
