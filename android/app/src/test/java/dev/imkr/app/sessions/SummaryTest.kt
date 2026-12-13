package dev.imkr.app.sessions

import dev.imkr.app.doing
import dev.imkr.app.pane
import dev.imkr.app.session
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Session

class SummaryTest {
    private fun agent(
        name: String,
        vararg states: AgentState,
    ): Session {
        val panes = states.mapIndexed { i, state -> pane(i, "claude", i + 1, name).doing(state, 10) }
        return session(name, *panes.toTypedArray())
    }

    /** What [summary] shows, as the row draws it in text. */
    private fun text(summary: Summary): String = hiddenMarks(summary).text

    @Test
    fun `only working agents are counted as working`() {
        val working = listOf(agent("a", AgentState.WORKING, AgentState.WORKING), agent("b", AgentState.WORKING))
        val summary = summaryOf(working)
        assertEquals(Summary(agents = mapOf(AgentState.WORKING to 3)), summary)
        assertEquals("●3", text(summary))
    }

    /** Bug #1804: waiting for its own job in the background is no done one, and needs nobody. */
    @Test
    fun `an agent waiting in the background counts as working`() {
        val summary = summaryOf(listOf(agent("a", AgentState.BACKGROUND, AgentState.WORKING)))
        assertEquals(Summary(agents = mapOf(AgentState.WORKING to 2)), summary)
        assertEquals("●2", text(summary))
    }

    @Test
    fun `only waiting, a blocked agent and a keeper that asks`() {
        val asks = session("keeper").copy(keeper = true, questions = 2u)
        val summary = summaryOf(listOf(asks, agent("b", AgentState.BLOCKED)))
        assertEquals(Summary(questions = 2, agents = mapOf(AgentState.BLOCKED to 1)), summary)
        assertEquals("?2 ◆1", text(summary))
    }

    @Test
    fun `mixed, in the dots' order with idle left out`() {
        val summary =
            summaryOf(
                listOf(
                    agent("a", AgentState.DONE, AgentState.WORKING, AgentState.IDLE),
                    agent("b", AgentState.FAILED, AgentState.BLOCKED),
                    agent("c", AgentState.WORKING).copy(questions = 1u),
                ),
            )
        assertEquals("?1 ◆1 ✗1 ●2 ✦1", text(summary))
    }

    @Test
    fun `nothing, idle agents and shells, is empty and draws nothing`() {
        val summary = summaryOf(listOf(agent("a", AgentState.IDLE), session("shell", pane(0, "zsh", 1, "s"))))
        assertTrue(summary.isEmpty)
        assertEquals("", text(summary))
        assertTrue(summaryOf(emptyList()).isEmpty)
    }

    /**
     * A keeper, its bee that works, that bee's bee that is blocked and asks,
     * and a session after them that works: the keeper counts all of its bees
     * down to the deepest, the bee only its own, the session none.
     */
    private val machine =
        Machine(
            host = null,
            name = "box",
            problem = null,
            sessions =
                listOf(
                    agent("keeper", AgentState.WORKING).copy(keeper = true),
                    agent("bee", AgentState.WORKING).copy(depth = 1u),
                    agent("bee2", AgentState.BLOCKED).copy(depth = 2u, questions = 1u),
                    agent("other", AgentState.WORKING),
                ),
            closed = emptyList(),
        )

    private fun hidden(folds: Map<String, Boolean>): Map<String, String> =
        treeRows(listOf(machine), folds).associate { row ->
            when (row) {
                is Row.MachineRow -> row.machine.name to text(row.hidden)
                is Row.SessionRow -> row.session.name to text(row.hidden)
                else -> "" to ""
            }
        } - ""

    @Test
    fun `a shut keeper counts its bees down to the deepest, not its own agent`() {
        assertEquals("?1 ◆1 ●1", hidden(mapOf("session::keeper" to false))["keeper"])
    }

    @Test
    fun `a shut bee counts its own bee only`() {
        val rows = hidden(mapOf("session::bee" to false))
        assertEquals("?1 ◆1", rows["bee"])
        assertEquals("", rows["keeper"])
    }

    @Test
    fun `open rows and a shut session without bees show nothing`() {
        assertEquals(mapOf("box" to "", "keeper" to "", "bee" to "", "bee2" to "", "other" to ""), hidden(emptyMap()))
        assertEquals("", hidden(mapOf("session::other" to false))["other"])
    }

    @Test
    fun `a shut machine counts every session on it`() {
        assertEquals(mapOf("box" to "?1 ◆1 ●3"), hidden(mapOf("machine:box" to false)))
    }
}
