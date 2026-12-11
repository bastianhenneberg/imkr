package dev.imkr.app.pane

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.State
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

/**
 * The session a pane belongs to, its windows and their panes, for the window
 * tabs and the layout over the pane. Known at once from the machine's last
 * answer ([seen], which the session list keeps too), then asked again every
 * [pollEvery] while the screen collects [session]; a failed look keeps what
 * was known (the pane's own reading says what is wrong).
 */
class WindowsViewModel(
    private val client: Client,
    io: CoroutineDispatcher,
    private val host: String?,
    private val name: String,
    seen: MutableStateFlow<State?>,
    pollEvery: Duration = 5.seconds,
) : ViewModel(client) {
    private val looking =
        flow {
            while (true) {
                val answer = withContext(io) { asking { client.state() } }
                if (answer is Answer.Ok) seen.value = answer.value
                emit(Unit)
                delay(pollEvery)
            }
        }

    val session: StateFlow<Session?> =
        combine(seen, looking) { state, _ -> state?.let(::find) }
            .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_AFTER_MS), seen.value?.let(::find))

    private fun find(state: State): Session? =
        state.machines
            .asSequence()
            .flatMap { it.sessions }
            .firstOrNull { it.host == host && it.name == name }

    private companion object {
        /** Asking stops this long after the screen stops looking (a rotation is shorter). */
        const val STOP_AFTER_MS = 5_000L
    }
}
