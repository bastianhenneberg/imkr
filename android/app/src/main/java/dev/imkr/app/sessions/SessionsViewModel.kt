package dev.imkr.app.sessions

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.imkr_mobile.State
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

sealed interface SessionsUiState {
    data object Loading : SessionsUiState

    /** What the machine showed last; [problem] if the latest look failed. */
    data class Shown(
        val state: State,
        val refreshing: Boolean = false,
        val problem: Problem? = null,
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
 * the background — and at once on [refresh].
 */
class SessionsViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    pollEvery: Duration = 5.seconds,
) : ViewModel(client) {
    private val refreshes = Channel<Unit>(Channel.CONFLATED)
    private var last: SessionsUiState = SessionsUiState.Loading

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
        }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), last)

    /** Pull to refresh, or retry after a failure. */
    fun refresh() {
        refreshes.trySend(Unit)
    }

    private suspend fun look(before: SessionsUiState): SessionsUiState =
        when (val answer = withContext(io) { asking { client.state() } }) {
            is Answer.Ok -> {
                SessionsUiState.Shown(answer.value)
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
