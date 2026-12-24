package dev.imkr.app

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.unit.dp
import com.github.takahirom.roborazzi.captureRoboImage
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.sessions.Folds
import dev.imkr.app.sessions.ListFilter
import dev.imkr.app.sessions.SessionsActions
import dev.imkr.app.sessions.SessionsBar
import dev.imkr.app.sessions.SessionsScreen
import dev.imkr.app.sessions.SessionsUiState
import dev.imkr.app.sessions.SymbolsLegend
import dev.imkr.app.start.Launch
import dev.imkr.app.ui.ImkrTheme
import dev.imkr.app.update.Release
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.AgentState.BACKGROUND
import uniffi.imkr_mobile.AgentState.BLOCKED
import uniffi.imkr_mobile.AgentState.DONE
import uniffi.imkr_mobile.AgentState.FAILED
import uniffi.imkr_mobile.AgentState.IDLE
import uniffi.imkr_mobile.AgentState.WORKING
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Session

/**
 * The session list's symbols, case by case, compared with the PNGs in
 * src/test/screenshots as [ScreenshotTest] does: the bee after a keeper's
 * dots in each state of its bees, the tree's lines in the colours of what
 * they come from, shut rows, and the legend. A tall phone, so each case
 * shows whole.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = TALL)
class SymbolsScreenshotTest {
    @get:Rule val compose = createComposeRule()

    private val actions =
        object : SessionsActions {
            override fun answers(
                host: String?,
                session: String,
            ) = Unit

            override fun openLaunch(launch: Launch) = Unit

            override fun dropLaunch(launch: Launch) = Unit

            override fun close(session: Session) = Unit

            override fun newSession() = Unit

            override fun refresh() = Unit

            override fun open(
                at: PaneAddress,
                label: String,
            ) = Unit

            override fun fold(
                key: String,
                open: Boolean,
            ) = Unit

            override fun questions(
                host: String?,
                session: String,
            ) = Unit

            override fun settings(device: String) = Unit

            override fun update(release: Release) = Unit

            override fun cancelUpdate() = Unit

            override fun filter(filter: ListFilter) = Unit

            override fun later(
                session: Session,
                on: Boolean,
            ) = Unit
        }

    private var ids = 0

    /** A session with one agent in [state] in window 1, or a shell for `null`. */
    private fun one(
        name: String,
        state: AgentState?,
    ): Session {
        val pane = pane(ids++, if (state == null) "zsh" else "claude", 1, name)
        return session(name, if (state == null) pane else pane.doing(state, SINCE))
    }

    /** A keeper at work with a bee in each of [states], its bees shut to one row each. */
    private fun keeper(
        name: String,
        vararg states: AgentState,
    ): List<Session> =
        listOf(one(name, WORKING).copy(keeper = true)) +
            states.mapIndexed { i, state -> one("$name-${i + 1}", state).copy(depth = 1u) }

    private fun show(
        name: String,
        machines: List<Machine>,
        folds: Map<String, Boolean>,
    ) {
        compose.setContent {
            ImkrTheme {
                val state = SessionsUiState.Shown(STATE.copy(machines = machines), folds = folds)
                SessionsScreen(SessionsBar("codingmachine", "Pixel 9"), state, actions)
            }
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/$name.png")
    }

    private fun machine(
        name: String,
        sessions: List<Session>,
        host: String? = null,
    ) = Machine(host = host, name = name, problem = null, sessions = sessions, closed = emptyList())

    /**
     * Five keepers, each at work itself: its bees all done (a green bee), one
     * at work among done ones (yellow), one waiting for the person among
     * others (red), one failed (magenta), all waiting for a job in the
     * background (dim).
     */
    @Test
    fun `a keeper's bee takes the colour of its most urgent bee`() {
        val sessions =
            keeper("all-done", DONE, DONE) +
                keeper("one-works", DONE, WORKING, DONE) +
                keeper("one-waits", WORKING, BLOCKED, DONE) +
                keeper("one-failed", WORKING, FAILED) +
                keeper("background", BACKGROUND, BACKGROUND)
        val bees = sessions.filter { it.depth > 0u }.associate { Folds.session(it).first to false }
        show("symbols_cases", listOf(machine("codingmachine", sessions)), bees)
    }

    /**
     * One keeper's tree open: its windows at work, waiting with a shell beside
     * it and idle; a bee at work with a bee of its own that is done (a row with
     * two bees: what it is before the name, how its bees are after the dots),
     * and a bee that is done. Each line in the colour of what it comes from: the
     * machine's cyan, the keeper's and the bees' honey, a window's colour.
     */
    @Test
    fun `tree lines take the colour of what they come from`() {
        val keeper =
            session(
                "imkr",
                pane(0, "claude", 1, "imkr").doing(WORKING, SINCE),
                pane(1, "claude", 2, "web").doing(BLOCKED, SINCE),
                pane(2, "zsh", 2, "web"),
                pane(3, "claude", 3, "docs").doing(IDLE, SINCE),
            ).copy(keeper = true, questions = 1u)
        val sessions =
            listOf(
                keeper,
                session("api", pane(4, "claude", 1, "api").doing(WORKING, SINCE)).copy(depth = 1u),
                session("api-tests", pane(5, "claude", 1, "api-tests").doing(DONE, SINCE)).copy(depth = 2u),
                session("docs", pane(6, "claude", 1, "docs").doing(DONE, SINCE)).copy(depth = 1u),
            )
        show("symbols_lines", listOf(machine("codingmachine", sessions)), emptyMap())
    }

    /**
     * The sidebar's `big_tree` (src/sidebar.rs tests): a keeper with three bees, one with a bee of its own,
     * a window of two panes, an agent in every state, and a session of its own. A line has the colour of
     * what it comes from; no state colours one.
     */
    @Test
    fun `a bigger tree as the sidebar draws it`() {
        val keeper =
            session(
                "imkr",
                pane(0, "claude", 1, "imkr").doing(WORKING, SINCE),
                pane(1, "claude", 2, "web").doing(BLOCKED, SINCE),
                pane(2, "zsh", 2, "web"),
                pane(3, "claude", 3, "docs").doing(DONE, SINCE),
            ).copy(keeper = true)
        val bee = { name: String, depth: UByte, id: Int, state: AgentState ->
            session(name, pane(id, "claude", 1, name).doing(state, SINCE)).copy(depth = depth)
        }
        val sessions =
            listOf(
                keeper,
                bee("api", 1u, 4, WORKING),
                bee("api-tests", 2u, 5, FAILED),
                bee("review", 1u, 6, IDLE),
                bee("notes", 1u, 7, DONE),
                session("site", pane(8, "zsh", 1, "site")),
            )
        show("symbols_big_tree", listOf(machine("codingmachine", sessions)), emptyMap())
    }

    /**
     * Shut rows: a keeper with a bee that asks keeps its own dots and adds the
     * questions under it as their button, then its bee; a shut machine a bee
     * for all of its sessions.
     */
    @Test
    fun `shut rows show the questions under them and the bee`() {
        val home =
            keeper("imkr", WORKING, DONE).let { sessions ->
                sessions.mapIndexed { i, s -> if (i == 1) s.copy(questions = 2u) else s }
            } + keeper("site", DONE)
        val laptop = keeper("lab", BLOCKED, WORKING).map { it.copy(host = "laptop") }
        val folds = mapOf("session::imkr" to false, "machine:laptop" to false)
        show("symbols_shut", listOf(machine("codingmachine", home), machine("laptop", laptop, "laptop")), folds)
    }

    @Test
    fun `the legend draws every symbol as the list does`() {
        compose.setContent {
            ImkrTheme { Surface { SymbolsLegend(Modifier.padding(16.dp)) } }
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/symbols_legend.png")
    }
}

private const val TALL = "w412dp-h1600dp-xxhdpi"

private const val SINCE = 60
