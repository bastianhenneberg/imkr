package dev.imkr.app.start

import android.view.View
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import dev.imkr.app.core.Problem
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.SessionStarts

@RunWith(RobolectricTestRunner::class)
class NewSessionScreenTest {
    @get:Rule val compose = createComposeRule()

    private val asked = mutableListOf<Any?>()

    private val actions =
        object : NewSessionActions {
            override fun back() {
                asked += "back"
            }

            override fun choose(host: String?) {
                asked += "on $host"
            }

            override fun into(folder: String) {
                asked += "into $folder"
            }

            override fun up() {
                asked += "up"
            }

            override fun home() {
                asked += "home"
            }

            override fun starts(starts: SessionStarts) {
                asked += starts
            }

            override fun start() {
                asked += "start"
            }
        }

    private val machines = listOf(Place(null, "codingmachine"), Place("laptop", "laptop"))

    private fun show(state: NewSessionUiState) {
        compose.setContent { NewSessionScreen(state, TextFieldState(), TextFieldState(), actions) }
    }

    /** [text] in the form, scrolled to: the list is longer than the test's screen. */
    private fun seen(text: String) = scrolledTo(text).assertExists()

    private fun scrolledTo(text: String): SemanticsNodeInteraction {
        compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText(text))
        return compose.onNodeWithText(text)
    }

    @Test
    fun `machine, agent, folders and the start, in the folder shown`() {
        show(NewSessionUiState(machines, host = "laptop", dir = "~/Development", folders = listOf("api", "site")))
        compose.onNodeWithText("laptop").assertIsSelected()
        compose.onNodeWithText("Agent").assertIsSelected()
        compose.onNodeWithText("First message to the agent (optional)").assertExists()
        compose.onNodeWithText("codingmachine").performClick()
        scrolledTo("site").performClick()
        scrolledTo("Up").performClick()
        scrolledTo("Home").performClick()
        scrolledTo("Shell").performClick()
        compose.onNodeWithText("Start in ~/Development").performClick()
        compose.onNodeWithContentDescription("Back").performClick()
        assertEquals(
            listOf<Any?>("on null", "into site", "up", "home", SessionStarts.SHELL, "start", "back"),
            asked,
        )
    }

    @Test
    fun `a shell takes no first message`() {
        show(NewSessionUiState(machines, starts = SessionStarts.SHELL, folders = emptyList()))
        compose.onNodeWithText("First message to the agent (optional)").assertDoesNotExist()
        seen("No folders in here.")
        // Home is where it is already.
        scrolledTo("Home").assertIsNotEnabled()
    }

    @Test
    fun `while it starts, the loading screen is in the form's place, and back leaves it running`() {
        val launch = Launch(1, NewSession("laptop", "~/api", "work", SessionStarts.AGENT, null), "laptop", 0)
        show(NewSessionUiState(machines, folders = listOf("api"), launch = launch))
        compose.onNodeWithText("Starting work").assertExists()
        compose.onNodeWithText("Start in ~").assertDoesNotExist()
        compose.onNodeWithText("Continue in the background").performClick()
        assertEquals(listOf<Any?>("back"), asked)
    }

    @Test
    fun `a machine too old for it says so, and nothing can be started there`() {
        show(NewSessionUiState(machines, folders = emptyList(), foldersProblem = Problem.TooOld))
        seen("The imkr on the machine is too old for this: update it there.")
        compose.onNodeWithText("Start in ~").assertIsNotEnabled()
    }

    @Test
    fun `a refused start says why beside the button`() {
        val refused = Problem.Server(409, "there is a session site already")
        show(NewSessionUiState(machines, folders = (1..30).map { "folder$it" }, problem = refused))
        compose.onNodeWithText("The machine said: there is a session site already (HTTP 409).").assertExists()
    }

    @Test
    fun `the start button is above Android's navigation bar`() {
        lateinit var view: View
        compose.setContent {
            view = LocalView.current
            NewSessionScreen(NewSessionUiState(machines = machines), TextFieldState(), TextFieldState(), actions)
        }
        val start = hasText("Start in", substring = true)
        val without = compose.onNode(start).getUnclippedBoundsInRoot().bottom
        val bar = Insets.of(0, 0, 0, BAR)
        val insets = WindowInsetsCompat.Builder().setInsets(WindowInsetsCompat.Type.navigationBars(), bar).build()
        compose.runOnUiThread { ViewCompat.dispatchApplyWindowInsets(view, insets) }
        val raised = without - compose.onNode(start).getUnclippedBoundsInRoot().bottom
        assertEquals(BAR.toFloat(), with(compose.density) { raised.toPx() }, 1f)
    }

    private companion object {
        /** The height of a navigation bar with three buttons, in pixels. */
        const val BAR = 48
    }
}
