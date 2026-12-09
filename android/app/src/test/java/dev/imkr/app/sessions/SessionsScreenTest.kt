package dev.imkr.app.sessions

import androidx.compose.ui.test.hasScrollAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import dev.imkr.app.STATE
import dev.imkr.app.core.Problem
import dev.imkr.app.pane.PaneAddress
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SessionsScreenTest {
    @get:Rule val compose = createComposeRule()

    private var refreshed = 0
    private val opened = mutableListOf<Pair<PaneAddress, String>>()
    private var unpaired = 0

    private val actions =
        object : SessionsActions {
            override fun refresh() {
                refreshed++
            }

            override fun open(
                at: PaneAddress,
                label: String,
            ) {
                opened += at to label
            }

            override fun unpair() {
                unpaired++
            }
        }

    private fun show(state: SessionsUiState) {
        compose.setContent { SessionsScreen("proofbox", "Pixel 8", state, actions) }
    }

    @Test
    fun `sessions of every machine with their panes and agent states`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithText("work").assertExists()
        compose.onNodeWithText("claude · imkr").assertExists()
        compose.onNodeWithText("Reviewing the diff").assertExists()
        // imkr's "blocked" reads as waiting, with how long.
        compose.onNodeWithText("waiting").assertExists()
        compose.onNodeWithText("for 2 minutes").assertExists()
        compose.onNodeWithText("zsh · imkr").assertExists()
        compose.onNodeWithText("(stopped)").assertExists()
        compose.onNodeWithText("laptop").assertExists()
        // Below the fold: scrolled to, as a person would.
        compose.onNode(hasScrollAction()).performScrollToNode(hasText("codex · notes"))
        compose.onNodeWithText("working").assertExists()
    }

    @Test
    fun `a pane opens with its machine, session and number`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithText("zsh · imkr").performClick()
        compose.onNode(hasScrollAction()).performScrollToNode(hasText("codex · notes"))
        compose.onNodeWithText("codex · notes").performClick()
        assertEquals(
            listOf(
                PaneAddress(null, "work", 2u) to "zsh in work",
                PaneAddress("laptop", "notes", 4u) to "codex in notes",
            ),
            opened,
        )
    }

    @Test
    fun `an unreachable machine can be retried`() {
        show(SessionsUiState.Failed(Problem.Unreachable("100.64.1.2", 7681, "nothing listens there")))
        compose.onNodeWithText("Cannot reach 100.64.1.2, port 7681: nothing listens there.").assertExists()
        compose.onNodeWithText("Try again").performClick()
        assertEquals(1, refreshed)
    }

    @Test
    fun `stale sessions say why`() {
        show(SessionsUiState.Shown(STATE, problem = Problem.Server(500, "broken")))
        compose.onNodeWithText("Not up to date: The machine said: broken (HTTP 500).").assertExists()
        compose.onNodeWithText("work").assertExists()
    }

    @Test
    fun `unpairing asks first and says what the machine keeps`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithText("Unpair").performClick()
        compose.onNodeWithText("Unpair from proofbox?").assertExists()
        compose
            .onNodeWithText(
                "This phone forgets the pairing and its key. The machine keeps listing this device as " +
                    "“Pixel 8” until you run there: imkr remote forget 'Pixel 8'",
            ).assertExists()
        compose.onNodeWithText("Cancel").performClick()
        compose.onNodeWithText("Unpair from proofbox?").assertDoesNotExist()
        assertEquals(0, unpaired)
        compose.onNodeWithText("Unpair").performClick()
        // The dialog's button, not the bar's: the bar's is the first in the tree.
        compose.onAllNodesWithText("Unpair")[1].performClick()
        assertEquals(1, unpaired)
    }
}
