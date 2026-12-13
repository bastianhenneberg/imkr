package dev.imkr.app.start

import androidx.compose.foundation.text.input.TextFieldState
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.Problem
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.StartedSession
import uniffi.imkr_mobile.State

/** A machine a session can start on: [host] as the core names it, `null` for the paired one. */
data class Place(
    val host: String?,
    val name: String,
)

/**
 * The "new session" form: the machines that answer, the one chosen ([host]),
 * the folder [dir] there and the folders in it (`null` while they are read),
 * what the session runs at first; [starting] while the machine starts it,
 * [started] once it did.
 */
data class NewSessionUiState(
    val machines: List<Place> = emptyList(),
    val host: String? = null,
    val dir: String = HOME,
    val folders: List<String>? = null,
    val foldersProblem: Problem? = null,
    val starts: SessionStarts = SessionStarts.AGENT,
    val starting: Boolean = false,
    val problem: Problem? = null,
    val started: StartedSession? = null,
) {
    /** Where the session would start, as the name field suggests it: the folder's last name. */
    val folderName: String
        get() = dir.trimEnd('/').substringAfterLast('/').ifEmpty { dir }

    /** Whether [dir] has a folder above it here: `~` goes on to `/`, `/` is the top. */
    val canGoUp: Boolean
        get() = dir != "/"
}

/** The home on every machine, where the form starts. */
const val HOME = "~"

/**
 * Starts a session on the paired machine or one behind it ([NewSessionUiState]).
 * The machines come from what the session list saw last ([seen]); once
 * started, the machine is asked again and [seen] holds the new session, so
 * the lists show it at once.
 */
class NewSessionViewModel(
    private val client: Client,
    private val io: CoroutineDispatcher,
    private val seen: MutableStateFlow<State?>,
) : ViewModel(client) {
    private val shown = MutableStateFlow(NewSessionUiState())
    val state: StateFlow<NewSessionUiState> = shown.asStateFlow()

    /** The session's name; empty: the folder's. */
    val name = TextFieldState()

    /** Typed into the agent once it is ready; never into a shell. */
    val message = TextFieldState()

    private var listing: Job? = null

    init {
        viewModelScope.launch {
            val state = seen.value ?: (withContext(io) { asking { client.state() } } as? Answer.Ok)?.value
            state?.let { seen.value = it }
            shown.update { it.copy(machines = state?.let(::places).orEmpty()) }
            list()
        }
    }

    /** The machine to start on; the folders are read there, from its home. */
    fun choose(host: String?) {
        if (host == shown.value.host) return
        shown.update { it.copy(host = host, dir = HOME, problem = null) }
        list()
    }

    /** Into [folder], one of those listed. */
    fun into(folder: String) {
        val dir = shown.value.dir
        shown.update { it.copy(dir = if (dir.endsWith('/')) "$dir$folder" else "$dir/$folder") }
        list()
    }

    /** One folder up; above the home is the top, `/`. */
    fun up() {
        val dir = shown.value.dir
        val above =
            when {
                dir == HOME || !dir.contains('/') -> "/"
                dir.startsWith("$HOME/") && dir.count { it == '/' } == 1 -> HOME
                else -> dir.substringBeforeLast('/').ifEmpty { "/" }
            }
        shown.update { it.copy(dir = above) }
        list()
    }

    /** Back to the home. */
    fun home() {
        shown.update { it.copy(dir = HOME) }
        list()
    }

    fun starts(starts: SessionStarts) {
        shown.update { it.copy(starts = starts) }
    }

    /** Starts it; the machine answers once the agent is ready or asks something first. */
    fun start() {
        val now = shown.value
        if (now.starting) return
        shown.update { it.copy(starting = true, problem = null) }
        val asked =
            NewSession(
                host = now.host,
                dir = now.dir,
                name =
                    name.text
                        .toString()
                        .trim()
                        .ifEmpty { null },
                starts = now.starts,
                message =
                    message.text
                        .toString()
                        .takeIf { now.starts == SessionStarts.AGENT && it.isNotBlank() },
            )
        viewModelScope.launch {
            when (val answer = withContext(io) { asking { client.startSession(asked) } }) {
                is Answer.Ok -> {
                    (withContext(io) { asking { client.state() } } as? Answer.Ok)?.let { seen.value = it.value }
                    shown.update { it.copy(starting = false, started = answer.value) }
                }

                is Answer.Err -> {
                    shown.update { it.copy(starting = false, problem = answer.problem) }
                }
            }
        }
    }

    private fun list() {
        val (host, dir) = shown.value.let { it.host to it.dir }
        shown.update { it.copy(folders = null, foldersProblem = null) }
        listing?.cancel()
        listing =
            viewModelScope.launch {
                val answer = withContext(io) { asking { client.folders(host, dir) } }
                shown.update {
                    when (answer) {
                        is Answer.Ok -> it.copy(folders = answer.value)
                        is Answer.Err -> it.copy(folders = emptyList(), foldersProblem = answer.problem)
                    }
                }
            }
    }

    /** The machines of [state] that answered: the paired one first. */
    private fun places(state: State): List<Place> =
        state.machines
            .filter { it.problem == null }
            .map { Place(it.host, it.name) }
}
