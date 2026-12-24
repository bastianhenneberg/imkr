package dev.imkr.app.start

import dev.imkr.app.core.Answer
import dev.imkr.app.core.Client
import dev.imkr.app.core.asking
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.StartedSession
import uniffi.imkr_mobile.State
import java.util.concurrent.atomic.AtomicInteger

/**
 * A session being started: what was [asked], on [machine], [since] when (the
 * phone's clock since it booted, in milliseconds); [left] once the person
 * went on in the app without waiting for it; [outcome] once the machine
 * answered.
 */
data class Launch(
    val id: Int,
    val asked: NewSession,
    val machine: String,
    val since: Long,
    val left: Boolean = false,
    val outcome: Answer<StartedSession>? = null,
) {
    /** The session's name: the one given, or the folder's until the machine says. */
    val name: String
        get() = (outcome as? Answer.Ok)?.value?.session ?: asked.name ?: lastName(asked.dir)
}

/** The last folder of [dir]; the home or the top as it is written. */
internal fun lastName(dir: String): String = dir.trimEnd('/').substringAfterLast('/').ifEmpty { dir }

/**
 * The sessions being started, on calls that outlive the form ([scope]): the
 * machine takes up to minutes until an agent is ready. What nobody waits for
 * any more ([leave]) stays listed, and is handed to [report] once it is
 * through. A started session is looked for at once, so [seen] holds it.
 */
class Launches(
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val seen: MutableStateFlow<State?>,
    private val now: () -> Long,
    private val report: (Launch) -> Unit,
) {
    private val running = MutableStateFlow(emptyList<Launch>())
    val all: StateFlow<List<Launch>> = running.asStateFlow()

    private val numbers = AtomicInteger()

    /** Starts what is [asked] on [machine], over a connection of its own from [connect]. */
    fun begin(
        asked: NewSession,
        machine: String,
        connect: () -> Client,
    ): Launch {
        val launch = Launch(numbers.incrementAndGet(), asked, machine, now())
        running.update { it + launch }
        scope.launch(io) {
            val outcome =
                connect().use { client ->
                    asking { client.startSession(asked) }.also { started ->
                        val state = if (started is Answer.Ok) asking { client.state() } else null
                        // Not after unpairing: that state is another machine's.
                        if (state is Answer.Ok && running.value.any { it.id == launch.id }) seen.value = state.value
                    }
                }
            running
                .updateAndGet { all -> all.map { if (it.id == launch.id) it.copy(outcome = outcome) else it } }
                .firstOrNull { it.id == launch.id && it.left }
                ?.let(report)
        }
        return launch
    }

    /** The person no longer waits for launch [id]: it stays listed. */
    fun leave(id: Int) = running.update { all -> all.map { if (it.id == id) it.copy(left = true) else it } }

    /** Launch [id] was seen through: off the list. */
    fun drop(id: Int) = running.update { all -> all.filter { it.id != id } }

    /** The pairing is gone, and with it what it started. */
    fun clear() {
        running.value = emptyList()
    }
}
