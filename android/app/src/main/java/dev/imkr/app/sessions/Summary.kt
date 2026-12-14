package dev.imkr.app.sessions

import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Session

/**
 * How the sessions under a row are, in one mark: the state of the most urgent
 * of them and how many are in it (src/sidebar.rs `hive_state`). The row draws
 * it as a bee in that state's colour with the number.
 */
data class Hive(
    val state: AgentState,
    val count: Int,
)

/**
 * What goes on under a row. [hive] is its mark, shown open or shut while there
 * are sessions under it. Shut, the row also carries their open [questions],
 * shown as a chip so no question hides behind its arrow, and how many of their
 * agents are in each state ([agents]) for a screen reader to say in words.
 */
data class Summary(
    val questions: Int = 0,
    val agents: Map<AgentState, Int> = emptyMap(),
    val hive: Hive? = null,
) {
    /** Nothing to show: no question, no session under it. */
    val isEmpty: Boolean get() = questions == 0 && hive == null

    /** The states it counts and how many each, in the dots' order: waiting first, then failed, working, done. */
    val shown: List<Pair<AgentState, Int>> get() = SAID.mapNotNull { state -> agents[state]?.let { state to it } }

    companion object {
        val NONE = Summary()

        /** The states said in words, in the dots' order; idle ones are left out. */
        private val SAID = listOf(AgentState.BLOCKED, AgentState.FAILED, AgentState.WORKING, AgentState.DONE)
    }
}

/**
 * The mark of [sessions]: the most urgent state among them — waiting, failed,
 * working, done, idle — and how many are in it. One waiting for a job in the
 * background counts as working: not done, and nothing for the person to do;
 * the mark is [AgentState.BACKGROUND] (dim) only when every working one waits
 * so. `null` without sessions.
 */
fun hiveOf(sessions: List<Session>): Hive? {
    val states = sessions.map(::stateOf)
    val top = states.map(::counted).minByOrNull(::rank) ?: return null
    val those = states.filter { counted(it) == top }
    val dim = top == AgentState.WORKING && those.all { it == AgentState.BACKGROUND }
    return Hive(if (dim) AgentState.BACKGROUND else top, those.size)
}

/** The sessions under an open row: its mark alone, they show under it. */
fun openSummary(sessions: List<Session>): Summary = Summary(hive = hiveOf(sessions))

/**
 * What goes on in the [sessions] under a shut row: its mark, their questions,
 * and all of their agents by state for the words. One waiting for a job in the
 * background counts as working there too.
 */
fun shutSummary(sessions: List<Session>): Summary {
    val agents =
        sessions
            .flatMap { session -> session.panes.mapNotNull { it.agent } }
            .filter { it != AgentState.IDLE }
            .map(::counted)
            .groupingBy { it }
            .eachCount()
    return Summary(sessions.sumOf { it.questions.toInt() }, agents, hiveOf(sessions))
}

private fun counted(state: AgentState): AgentState = if (state == AgentState.BACKGROUND) AgentState.WORKING else state

private fun rank(state: AgentState): Int = STATE_ORDER.indexOf(state)
