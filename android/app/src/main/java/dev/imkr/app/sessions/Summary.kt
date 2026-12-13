package dev.imkr.app.sessions

import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Session

/**
 * What goes on in a shut part of the tree: its keepers' open [questions] and
 * how many of its agents are in each state the tree marks, idle ones left
 * out as the sidebar's shut tabs leave them out. A shut row shows it, so
 * nothing that works or waits hides behind its arrow.
 */
data class Summary(
    val questions: Int = 0,
    val agents: Map<AgentState, Int> = emptyMap(),
) {
    /** Nothing to show: no question, no agent but idle ones. */
    val isEmpty: Boolean get() = questions == 0 && agents.isEmpty()

    /** The states it counts and how many each, in the dots' order: waiting first, then failed, working, done. */
    val shown: List<Pair<AgentState, Int>> get() = ORDER.mapNotNull { state -> agents[state]?.let { state to it } }

    companion object {
        val NONE = Summary()

        /** The order of the dots (`AgentState::rank` in the core). */
        private val ORDER = listOf(AgentState.BLOCKED, AgentState.FAILED, AgentState.WORKING, AgentState.DONE)
    }
}

/**
 * What goes on in [sessions], all of their agents and questions together. One
 * waiting for a job in the background counts as working: not done, and
 * nothing for the person to do (src/sidebar.rs `below_marks`).
 */
fun summaryOf(sessions: List<Session>): Summary {
    val agents =
        sessions
            .flatMap { session -> session.panes.mapNotNull { it.agent } }
            .filter { it != AgentState.IDLE }
            .map { if (it == AgentState.BACKGROUND) AgentState.WORKING else it }
            .groupingBy { it }
            .eachCount()
    return Summary(sessions.sumOf { it.questions.toInt() }, agents)
}
