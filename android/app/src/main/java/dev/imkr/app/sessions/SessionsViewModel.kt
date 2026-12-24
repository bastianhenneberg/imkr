package dev.imkr.app.sessions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Look
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import dev.imkr.app.core.states
import dev.imkr.app.start.Launch
import dev.imkr.app.update.Release
import dev.imkr.app.update.UpdateState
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
     * [closeProblem] if closing one did. [filter]: which sessions are
     * shown. [updating]: how far updating the app to [update] is — not
     * the machine's, the app's [dev.imkr.app.update.Updater], put in by the screen;
     * so are [launches], the sessions the app starts in the background, and
     * [answers], whether keepers have the button for their answers.
     */
    data class Shown(
        val state: State,
        val update: Release? = null,
        val refreshing: Boolean = false,
        val problem: Problem? = null,
        val folds: Map<String, Boolean> = emptyMap(),
        val markProblem: Problem? = null,
        val closeProblem: Problem? = null,
        val filter: ListFilter = ListFilter(),
        val updating: UpdateState = UpdateState.Idle,
        val launches: List<Launch> = emptyList(),
        val answers: Boolean = true,
    ) : SessionsUiState

    /** Nothing to show yet: the first look failed. */
    data class Failed(
        val problem: Problem,
        val retrying: Boolean = false,
    ) : SessionsUiState

    /** The machine does not know this device any more. */
    data object Unpaired : SessionsUiState
}

/** This state with those of [launches] nobody waits for in the form, if it shows sessions. */
fun SessionsUiState.withLaunches(launches: List<Launch>): SessionsUiState =
    if (this is SessionsUiState.Shown) copy(launches = launches.filter { it.left }) else this

/** This state with the button for a keeper's answers or without, if it shows sessions. */
fun SessionsUiState.withAnswers(answersButton: Boolean): SessionsUiState =
    if (this is SessionsUiState.Shown) copy(answers = answersButton) else this

/** This state with the app's update at [updating], if it shows sessions. */
fun SessionsUiState.withUpdate(updating: UpdateState): SessionsUiState =
    if (this is SessionsUiState.Shown) copy(updating = updating) else this

/**
 * The sessions of the paired machine and the machines it reaches. Watches
 * them live while the screen is collecting [state] — not in the background
 * — and asks at once on [refresh]; a machine too old to watch is asked
 * every [pollEvery], and the agents' ages count on that often. [appVersion] is this app's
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

    /** The list's filter, as stored, then as last chosen; `null` while it loads. */
    private val filter = MutableStateFlow<ListFilter?>(null)

    init {
        viewModelScope.launch {
            val stored = withContext(io) { foldStore.load() }
            // Stored first, then what was folded while they loaded.
            folds.update { stored + it }
        }
        viewModelScope.launch {
            val stored = withContext(io) { foldStore.loadFilter() }
            // Chosen while it loaded: that stays.
            filter.update { it ?: stored }
        }
    }

    val state: StateFlow<SessionsUiState> =
        flow {
            // Unpaired ends it: asking again cannot help.
            if (last == SessionsUiState.Unpaired) return@flow emit(last)
            client.states(io, pollEvery, refreshes, ageEvery = pollEvery).collect { look ->
                last =
                    when (look) {
                        Look.Asking -> refreshing(last)
                        is Look.Answered -> shown(last, look.answer)
                    }
                emit(last)
            }
        }.combine(folds) { shown, folds -> if (shown is SessionsUiState.Shown) shown.copy(folds = folds) else shown }
            .combine(markProblem) { shown, problem ->
                if (shown is SessionsUiState.Shown) shown.copy(markProblem = problem) else shown
            }.combine(closeProblem) { shown, problem ->
                if (shown is SessionsUiState.Shown) shown.copy(closeProblem = problem) else shown
            }.combine(filter) { shown, filter ->
                if (shown is SessionsUiState.Shown) shown.copy(filter = filter ?: ListFilter()) else shown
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

    /** Shows the sessions [filter] leaves, and keeps it so. */
    fun filter(filter: ListFilter) {
        this.filter.value = filter
        viewModelScope.launch { withContext(io) { foldStore.saveFilter(filter) } }
    }

    /** Opens or shuts the group [key], and keeps it so. */
    fun fold(
        key: String,
        open: Boolean,
    ) {
        folds.update { it + (key to open) }
        viewModelScope.launch { withContext(io) { foldStore.save(key, open) } }
    }

    private fun shown(
        before: SessionsUiState,
        answer: Answer<State>,
    ): SessionsUiState =
        when (answer) {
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
        /** Watching stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}
