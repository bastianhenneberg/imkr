package dev.imkr.app.sessions

import dev.imkr.app.LookFixture
import dev.imkr.app.doing
import dev.imkr.app.pane
import dev.imkr.app.session
import dev.imkr.app.ui.Glyphs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.AgentState.BACKGROUND
import uniffi.imkr_mobile.AgentState.BLOCKED
import uniffi.imkr_mobile.AgentState.IDLE
import uniffi.imkr_mobile.AgentState.WORKING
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

    /** The bee's mark as text: the bee glyph and the number. */
    private fun mark(summary: Summary): String = summary.hive?.let { hiveMark(it).text }.orEmpty()

    /**
     * The bee takes the most urgent state among the sessions — waiting, failed,
     * working, done, idle — and counts the sessions in it, not their agents
     * (src/sidebar.rs `the_bee_takes_the_most_urgent_state_of_the_bees`).
     */
    @Test
    fun `the bee takes the most urgent state of the sessions under it`() {
        // The cases are in mobile/look/look.txt, which the iPhone app's tests read as well.
        val cases = LookFixture.hives
        assertEquals(8, cases.size)
        for ((states, want) in cases) {
            val sessions = states.mapIndexed { i, s -> agent("s$i", *s.toTypedArray()) }
            assertEquals("$states", want, hiveOf(sessions))
        }
        assertNull(hiveOf(emptyList()))
    }

    /** As the sidebar shows how long (src/sidebar.rs `age`), the values the iPhone app checks too. */
    @Test
    fun `an age is its largest whole unit`() {
        assertEquals(4, LookFixture.ages.size)
        for ((seconds, text) in LookFixture.ages) assertEquals(text, age(seconds))
    }

    @Test
    fun `the mark is a bee and the number, in the state's colour`() {
        val summary = shutSummary(listOf(agent("a", WORKING), agent("b", WORKING, BACKGROUND)))
        assertEquals(Glyphs.BEE + "2", mark(summary))
        val style = hiveMark(Hive(BLOCKED, 1)).spanStyles.map { it.item.color }
        assertTrue("$style", Glyphs.stateColor(BLOCKED) in style)
        // Idle grey, as an idle agent's dot.
        assertEquals(Glyphs.dot(IDLE, 1).color, Glyphs.stateColor(IDLE))
    }

    @Test
    fun `a shut row keeps its questions and says every agent in words`() {
        val asks = session("keeper").copy(keeper = true, questions = 2u)
        val summary = shutSummary(listOf(asks, agent("b", BLOCKED), agent("c", BACKGROUND, WORKING)))
        assertEquals(2, summary.questions)
        assertEquals(listOf(BLOCKED to 1, WORKING to 2), summary.shown)
        assertEquals(Hive(BLOCKED, 1), summary.hive)
    }

    @Test
    fun `an open row has the mark alone, and nothing under it is empty`() {
        val open = openSummary(listOf(agent("a", WORKING).copy(questions = 1u)))
        assertEquals(Summary(hive = Hive(WORKING, 1)), open)
        assertTrue(openSummary(emptyList()).isEmpty)
        assertTrue(shutSummary(emptyList()).isEmpty)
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
                    agent("keeper", WORKING).copy(keeper = true),
                    agent("bee", WORKING).copy(depth = 1u),
                    agent("bee2", BLOCKED).copy(depth = 2u, questions = 1u),
                    agent("other", WORKING),
                ),
            closed = emptyList(),
        )

    private fun hidden(folds: Map<String, Boolean>): Map<String, Summary> =
        treeRows(listOf(machine), folds).associate { row ->
            when (row) {
                is Row.MachineRow -> row.machine.name to row.hidden
                is Row.SessionRow -> row.session.name to row.hidden
                else -> "" to Summary.NONE
            }
        } - ""

    @Test
    fun `a keeper's bee counts its bees down to the deepest, open or shut`() {
        assertEquals(Summary(hive = Hive(BLOCKED, 1)), hidden(emptyMap())["keeper"])
        val shut = hidden(mapOf("session::keeper" to false))["keeper"]
        assertEquals(Summary(1, mapOf(WORKING to 1, BLOCKED to 1), Hive(BLOCKED, 1)), shut)
    }

    @Test
    fun `a bee counts its own bee only, a session without bees shows nothing`() {
        val rows = hidden(emptyMap())
        assertEquals(Hive(BLOCKED, 1), rows["bee"]?.hive)
        assertTrue(rows.getValue("bee2").isEmpty)
        assertTrue(rows.getValue("other").isEmpty)
        assertTrue(hidden(mapOf("session::other" to false)).getValue("other").isEmpty)
    }

    @Test
    fun `a machine shows its mark only while shut, of every session on it`() {
        assertTrue(hidden(emptyMap()).getValue("box").isEmpty)
        val shut = hidden(mapOf("machine:box" to false)).getValue("box")
        assertEquals(Hive(BLOCKED, 1), shut.hive)
        assertEquals(1, shut.questions)
    }
}
