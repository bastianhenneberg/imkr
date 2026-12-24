package dev.imkr.app.sessions

import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollToNode
import androidx.lifecycle.viewmodel.navigation3.rememberViewModelStoreNavEntryDecorator
import androidx.navigation3.runtime.NavEntry
import androidx.navigation3.runtime.rememberSaveableStateHolderNavEntryDecorator
import androidx.navigation3.ui.NavDisplay
import dev.imkr.app.STATE
import dev.imkr.app.doing
import dev.imkr.app.pane
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.session
import dev.imkr.app.start.Launch
import dev.imkr.app.ui.ImkrTheme
import dev.imkr.app.update.Release
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.SessionStarts

/**
 * Back from a pane, the session list is where it was: measured with the
 * app's own navigation (Navigation 3 with the decorators ImkrNavDisplay uses),
 * a list of many sessions scrolled far down, a pane opened over it and closed.
 */
@RunWith(RobolectricTestRunner::class)
class ScrollKeptTest {
    @get:Rule val compose = createComposeRule()

    private val many =
        STATE.copy(
            machines =
                listOf(
                    STATE.machines[0].copy(
                        sessions =
                            (1..40).map { i ->
                                session("work$i", pane(i, "claude", 1, "work$i").doing(AgentState.IDLE, i))
                            },
                        closed = emptyList<Session>(),
                    ),
                ),
        )

    private sealed interface Screen {
        data object List : Screen

        data object Pane : Screen
    }

    @Test
    fun `back from a pane the list is scrolled where it was`() {
        val stack = mutableStateListOf<Screen>(Screen.List)
        val actions =
            object : SessionsActions by NO_ACTIONS {
                override fun open(
                    at: PaneAddress,
                    label: String,
                ) {
                    stack.add(Screen.Pane)
                }
            }
        compose.setContent {
            ImkrTheme {
                NavDisplay(
                    backStack = stack,
                    onBack = { stack.removeAt(stack.lastIndex) },
                    entryDecorators =
                        listOf(
                            rememberSaveableStateHolderNavEntryDecorator(),
                            rememberViewModelStoreNavEntryDecorator(),
                        ),
                    entryProvider = { screen ->
                        NavEntry(screen) {
                            when (screen) {
                                Screen.List -> {
                                    val bar = SessionsBar("codingmachine", "Pixel 9")
                                    SessionsScreen(bar, SessionsUiState.Shown(many), actions)
                                }

                                Screen.Pane -> {
                                    Text("a pane")
                                }
                            }
                        }
                    },
                )
            }
        }
        compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("work35"))
        compose.onNodeWithText("work1", substring = false).assertDoesNotExist()
        compose.onNodeWithText("work35").assertExists()
        compose.runOnIdle { stack.add(Screen.Pane) }
        compose.onNodeWithText("a pane").assertExists()
        compose.runOnIdle { stack.removeAt(stack.lastIndex) }
        compose.onNodeWithText("work35").assertExists()
        compose.onNodeWithText("work1", substring = false).assertDoesNotExist()
    }

    @Test
    fun `a session started in the background is in sight, wherever the list is scrolled`() {
        var state by mutableStateOf<SessionsUiState>(SessionsUiState.Shown(many))
        compose.setContent { ImkrTheme { SessionsScreen(SessionsBar("codingmachine", "Pixel 9"), state, NO_ACTIONS) } }
        val asked = NewSession(null, "~/site", null, SessionStarts.AGENT, null)
        for (scrolled in listOf("work1", "work35")) {
            state = SessionsUiState.Shown(many)
            compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText(scrolled))
            state = SessionsUiState.Shown(many).withLaunches(listOf(Launch(1, asked, "codingmachine", 0, left = true)))
            compose.onNodeWithText("site", substring = true).assertIsDisplayed()
        }
    }
}

/** The list's actions in a test that asks nothing of them. */
private val NO_ACTIONS =
    object : SessionsActions {
        override fun answers(
            host: String?,
            session: String,
        ) = Unit

        override fun openLaunch(launch: Launch) = Unit

        override fun dropLaunch(launch: Launch) = Unit

        override fun refresh() = Unit

        override fun open(
            at: PaneAddress,
            label: String,
        ) = Unit

        override fun questions(
            host: String?,
            session: String,
        ) = Unit

        override fun later(
            session: Session,
            on: Boolean,
        ) = Unit

        override fun close(session: Session) = Unit

        override fun newSession() = Unit

        override fun fold(
            key: String,
            open: Boolean,
        ) = Unit

        override fun filter(filter: ListFilter) = Unit

        override fun settings(device: String) = Unit

        override fun update(release: Release) = Unit

        override fun cancelUpdate() = Unit
    }
