package dev.imkr.app.sessions

import dev.imkr.app.NOTHING_WAITS
import dev.imkr.app.STATE
import dev.imkr.app.WAITING_STATE
import dev.imkr.app.doing
import dev.imkr.app.pane
import dev.imkr.app.session
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Session

class WaitingTest {
    private fun List<Session>.names() = map { it.name }

    @Test
    fun `a keeper's question and a blocked agent wait, a failed or done one does not`() {
        assertEquals(listOf("imkr", "android4-design", "review"), waitingIn(WAITING_STATE).names())
        assertEquals(emptyList<String>(), waitingIn(NOTHING_WAITS).names())
    }

    /** Bug #1804: an agent waiting for its own job in the background needs nobody. */
    @Test
    fun `an agent waiting in the background does not wait for the person`() {
        val background = session("s", pane(1, "claude", 1, "a").doing(AgentState.BACKGROUND, 1))
        assertEquals(false, background.waits)
        assertEquals(true, background.copy(questions = 1u).waits)
    }

    @Test
    fun `the next starts after the session shown and goes round, leaving it out`() {
        // From android4-design: on to laptop's review, round to imkr at the top.
        assertEquals(listOf("review", "imkr"), waitingAfter(WAITING_STATE, null, "android4-design").names())
        // From the last one, round to the top.
        assertEquals(listOf("imkr", "android4-design"), waitingAfter(WAITING_STATE, "laptop", "review").names())
    }

    @Test
    fun `from a session that does not wait, the next waiting one after it`() {
        assertEquals(
            listOf("review", "imkr", "android4-design"),
            waitingAfter(WAITING_STATE, "laptop", "site").names(),
        )
    }

    @Test
    fun `sessions on other machines count, by machine and name`() {
        // A session of the same name elsewhere is not the one shown.
        val twin =
            WAITING_STATE.copy(
                machines =
                    WAITING_STATE.machines.map { machine ->
                        if (machine.name != "laptop") {
                            machine
                        } else {
                            val design =
                                session("android4-design", pane(9, "claude", 1, "d").doing(AgentState.BLOCKED, 1))
                                    .copy(host = "laptop")
                            machine.copy(sessions = machine.sessions + design)
                        }
                    },
            )
        val after = waitingAfter(twin, null, "android4-design")
        assertEquals(listOf("review", "android4-design", "imkr"), after.names())
        assertEquals("laptop", after[1].host)
    }

    @Test
    fun `a session not in the list starts from the top`() {
        assertEquals(
            listOf("imkr", "android4-design", "review"),
            waitingAfter(WAITING_STATE, null, "gone").names(),
        )
    }

    @Test
    fun `nothing waits, nothing to go to`() {
        assertEquals(emptyList<String>(), waitingAfter(NOTHING_WAITS, null, "imkr").names())
        // The only one that waits is the one shown.
        val home = STATE.machines[0]
        val alone = STATE.copy(machines = listOf(home.copy(sessions = home.sessions.take(1))))
        assertEquals(emptyList<String>(), waitingAfter(alone, null, "imkr").names())
    }

    @Test
    fun `a waiting session opens on its blocked agent, else its first agent, else its first pane`() {
        val blocked =
            session(
                "s",
                pane(1, "zsh", 1, "a"),
                pane(2, "claude", 1, "a").doing(AgentState.WORKING, 1),
                pane(3, "codex", 2, "a").doing(AgentState.BLOCKED, 1),
            )
        assertEquals(3uL, waitingPane(blocked)?.id)
        val asking = session("k", pane(1, "zsh", 1, "a"), pane(2, "claude", 1, "a").doing(AgentState.IDLE, 1))
        assertEquals(2uL, waitingPane(asking.copy(questions = 2u))?.id)
        assertEquals(1uL, waitingPane(session("z", pane(1, "zsh", 1, "a")))?.id)
        assertNull(waitingPane(session("empty")))
    }

    @Test
    fun `only what waits keeps the sessions above it and the machines that have one`() {
        val only = filtered(WAITING_STATE, NEEDS_ME)
        assertEquals(listOf("codingmachine", "laptop"), only.machines.map { it.name })
        assertEquals(listOf("imkr", "android4-design"), only.machines[0].sessions.names())
        assertEquals(listOf("review"), only.machines[1].sessions.names())
        assertEquals(emptyList<Session>(), only.machines[0].closed)
    }

    @Test
    fun `a waiting bee keeps its keeper, a quiet keeper alone goes`() {
        val machine = STATE.machines[0]
        // The keeper's question answered: it stays only as the bee's keeper.
        val quiet = machine.sessions.map { if (it.keeper) it.copy(questions = 0u) else it }
        val only = filtered(STATE.copy(machines = listOf(machine.copy(sessions = quiet))), NEEDS_ME)
        assertEquals(listOf("imkr", "android4-design"), only.machines[0].sessions.names())
        val noBee = quiet.filter { it.depth == 0.toUByte() }
        assertEquals(
            emptyList<String>(),
            filtered(STATE.copy(machines = listOf(machine.copy(sessions = noBee))), NEEDS_ME).machines.map { it.name },
        )
    }

    @Test
    fun `one machine alone, with or without needs me, a machine gone shows all`() {
        val laptop = ListFilter(machine = "laptop")
        assertEquals(listOf("laptop"), filtered(WAITING_STATE, laptop).machines.map { it.name })
        assertEquals(listOf("site", "notes", "review"), filtered(WAITING_STATE, laptop).machines[0].sessions.names())
        val both = filtered(WAITING_STATE, laptop.copy(needsMe = true))
        assertEquals(
            listOf("review"),
            both.machines
                .single()
                .sessions
                .names(),
        )
        assertNull(chosenMachine(WAITING_STATE, ListFilter(machine = "gone")))
        assertEquals(WAITING_STATE, filtered(WAITING_STATE, ListFilter(machine = "gone")))
        // Nothing waits on desktop: needs me leaves nothing there.
        assertEquals(emptyList<String>(), filtered(WAITING_STATE, ListFilter(true, "desktop")).machines.map { it.name })
    }

    @Test
    fun `needs me shows the windows where something waits`() {
        val all = WAITING_STATE.machines.flatMap { it.sessions }

        fun windows(name: String) = waitingWindows(all.first { it.name == name }).map { it.number }
        // Blocked in window 1; the shell's window 2 goes.
        assertEquals(listOf(1), windows("android4-design"))
        // Blocked in window 2 of laptop's review.
        assertEquals(listOf(2), windows("review"))
        // The keeper asks: the window of its agent, where the jump opens.
        assertEquals(listOf(1), windows("imkr"))
        // Not waiting itself: no windows.
        assertEquals(emptyList<Int>(), windows("site"))
    }
}

private val NEEDS_ME = ListFilter(needsMe = true)
