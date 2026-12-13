package dev.imkr.app.sessions

import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.State

/**
 * Whether the session waits for the person, as the list marks it: its keeper
 * asks (`?N`), or an agent in it is blocked (the red ◆).
 */
val Session.waits: Boolean
    get() = questions > 0u || panes.any { it.agent == AgentState.BLOCKED }

/** Every session of [state] that waits, in the list's order: machine by machine, each top down. */
fun waitingIn(state: State): List<Session> = state.machines.flatMap { machine -> machine.sessions.filter { it.waits } }

/**
 * The sessions that wait besides the one on [host] named [name], in the
 * list's order from the one after it, round past the end to the top; from
 * the top when it is not in the list. The first is the next one to go to.
 */
fun waitingAfter(
    state: State,
    host: String?,
    name: String,
): List<Session> {
    val all = state.machines.flatMap { it.sessions }
    val here = all.indexOfFirst { it.host == host && it.name == name }
    val round = all.drop(here + 1) + all.take(here.coerceAtLeast(0))
    return round.filter { it.waits }
}

/**
 * The pane to show of a waiting [session]: its first blocked agent's, else
 * its first agent's, else its first pane; `null` for a session without panes.
 */
fun waitingPane(session: Session): Pane? =
    session.panes.firstOrNull { it.agent == AgentState.BLOCKED }
        ?: session.panes.firstOrNull { it.agent != null }
        ?: session.panes.firstOrNull()

/**
 * The machine [filter] chooses, by its name: `null` for all of them, also
 * when the chosen one is not in [state] any more.
 */
fun chosenMachine(
    state: State,
    filter: ListFilter,
): String? = filter.machine?.takeIf { name -> state.machines.any { it.name == name } }

/** [state] with only the machine [filter] chooses, or all of them ([chosenMachine]). */
fun onMachine(
    state: State,
    filter: ListFilter,
): State {
    val chosen = chosenMachine(state, filter) ?: return state
    return state.copy(machines = state.machines.filter { it.name == chosen })
}

/**
 * [state] as [filter] leaves it: on its machine ([onMachine]), and with
 * "Needs me" only the sessions that wait and those above them in their tree
 * (a waiting bee keeps its keeper), on the machines that have one; nothing
 * stopped or closed.
 */
fun filtered(
    state: State,
    filter: ListFilter,
): State {
    val shown = onMachine(state, filter)
    if (!filter.needsMe) return shown
    return shown.copy(
        machines =
            shown.machines.mapNotNull { machine ->
                val kept = keptWaiting(machine)
                if (kept.isEmpty()) null else machine.copy(sessions = kept, closed = emptyList())
            },
    )
}

/**
 * The windows of [session] where something waits, for "Needs me": those with
 * a blocked agent, else (a keeper that asks) the window the jump opens
 * ([waitingPane]); none for a session that is only above a waiting one.
 */
fun waitingWindows(session: Session): List<Window> {
    val all = if (session.waits) windowsOf(session) else emptyList()
    val blocked = all.filter { window -> window.panes.any { it.agent == AgentState.BLOCKED } }
    val opened = waitingPane(session)?.window?.toInt()
    return blocked.ifEmpty { all.filter { it.number == opened } }
}

/** [machine]'s sessions that wait, and each one's sessions above it in the tree. */
private fun keptWaiting(machine: Machine): List<Session> {
    val sessions = machine.sessions
    return sessions.filterIndexed { i, session ->
        // A session is above the ones that follow it while they are deeper.
        session.waits || sessions.drop(i + 1).takeWhile { it.depth > session.depth }.any { it.waits }
    }
}
