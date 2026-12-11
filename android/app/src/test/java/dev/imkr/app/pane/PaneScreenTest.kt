package dev.imkr.app.pane

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTouchHeightIsEqualTo
import androidx.compose.ui.test.assertTouchWidthIsEqualTo
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import dev.imkr.app.core.Problem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey

@RunWith(RobolectricTestRunner::class)
class PaneScreenTest {
    @get:Rule val compose = createComposeRule()

    private val draft = TextFieldState()
    private val asked = mutableListOf<Any>()
    private var backs = 0

    private val actions =
        object : PaneActions {
            override fun send(enter: Boolean) {
                asked += if (enter) "send" else "type"
            }

            override fun key(key: PaneKey) {
                asked += key
            }

            override fun back() {
                backs++
            }

            override fun fit(fit: PaneFit) = Unit

            override fun phoneSize(on: Boolean) {
                asked += if (on) "phone size on" else "phone size off"
            }
        }

    private fun show(state: PaneUiState) {
        compose.setContent { PaneScreen("claude in work", state, draft, actions) }
    }

    @Test
    fun `shows the pane's text under its title`() {
        show(PaneUiState(text = "$ make test\nok: 42 passed"))
        compose.onNodeWithText("claude in work").assertExists()
        compose.onNodeWithText("$ make test\nok: 42 passed").assertExists()
    }

    @Test
    fun `send and type need a draft`() {
        show(PaneUiState(text = ""))
        compose.onNodeWithContentDescription("Send").assertIsNotEnabled()
        compose.onNodeWithText("Type").assertIsNotEnabled()
        draft.edit { append("yes") }
        compose.onNodeWithContentDescription("Send").assertIsEnabled().performClick()
        compose.onNodeWithText("Type").performClick()
        assertEquals(listOf<Any>("send", "type"), asked)
    }

    @Test
    fun `every key of the bar types its key`() {
        show(PaneUiState(text = ""))
        for (label in listOf("Esc", "Tab", "Enter", "Ctrl-C")) {
            compose.onNodeWithText(label).performScrollTo().performClick()
        }
        for (said in listOf("Up", "Down", "Left", "Right")) {
            compose.onNodeWithContentDescription(said).performScrollTo().performClick()
        }
        assertEquals(
            listOf(
                PaneKey.ESC,
                PaneKey.TAB,
                PaneKey.ENTER,
                PaneKey.CTRL_C,
                PaneKey.UP,
                PaneKey.DOWN,
                PaneKey.LEFT,
                PaneKey.RIGHT,
            ),
            asked,
        )
    }

    @Test
    fun `send and type are big enough to hit`() {
        show(PaneUiState(text = ""))
        compose.onNodeWithContentDescription("Send").assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
        compose.onNodeWithText("Type").assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
    }

    @Test
    fun `the field grows to four lines, then scrolls inside`() {
        show(PaneUiState(text = "$ "))
        val field = compose.onNodeWithTag(INPUT_TAG)
        val pane = compose.onNodeWithText("$ ")

        fun lines(count: Int): Pair<Dp, Dp> {
            draft.setTextAndPlaceCursorAtEnd(List(count) { "line $it" }.joinToString("\n"))
            compose.waitForIdle()
            return field.getUnclippedBoundsInRoot().height to pane.getUnclippedBoundsInRoot().height
        }
        val one = lines(1)
        val four = lines(INPUT_LINES)
        assertTrue("$one, $four", four.first > one.first)
        // Neither the field nor the pane above changes any more.
        assertEquals(four, lines(40))
    }

    @Test
    fun `nothing more is typed while typing`() {
        draft.edit { append("ls") }
        show(PaneUiState(text = "", sending = true))
        compose.onNodeWithContentDescription("Send").assertIsNotEnabled()
        compose.onNodeWithText("Type").assertIsNotEnabled()
        compose.onNodeWithText("Esc").assertIsNotEnabled()
    }

    @Test
    fun `problems are said, the text stays`() {
        show(
            PaneUiState(
                text = "$ ",
                readProblem = Problem.Server(500, "broken"),
                sendProblem = Problem.Unreachable("100.64.1.2", 7681, "no answer in time"),
            ),
        )
        compose.onNodeWithText("Not up to date: The machine said: broken (HTTP 500).").assertExists()
        compose.onNodeWithText("Cannot reach 100.64.1.2, port 7681: no answer in time.").assertExists()
        compose.onNodeWithText("$ ").assertExists()
    }

    @Test
    fun `the phone size switch shows the setting and switches it`() {
        show(PaneUiState(text = "$ ", phoneSize = true))
        compose.onNodeWithText("Phone size").assertDoesNotExist()
        compose
            .onNodeWithContentDescription("Phone size")
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
            .assertIsOn()
            .performClick()
        assertEquals(listOf<Any>("phone size off"), asked)
    }

    @Test
    fun `switched off, it says so and switches it on`() {
        show(PaneUiState(text = "$ ", phoneSize = false))
        compose.onNodeWithContentDescription("Phone size").assertIsOff().performClick()
        assertEquals(listOf<Any>("phone size on"), asked)
    }

    @Test
    fun `back goes back`() {
        show(PaneUiState(text = ""))
        compose.onNodeWithContentDescription("Back").performClick()
        assertEquals(1, backs)
    }
}
