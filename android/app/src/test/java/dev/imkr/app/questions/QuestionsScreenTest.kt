package dev.imkr.app.questions

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.text.TextLayoutResult
import dev.imkr.app.core.Problem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode

// Native graphics: text is measured as on a phone, so a cut row is cut.
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class QuestionsScreenTest {
    @get:Rule val compose = createComposeRule()

    private val did = mutableListOf<Any>()

    private val actions =
        object : QuestionsActions {
            override fun refresh() {
                did += "refresh"
            }

            override fun open(entry: Entry) {
                did += entry
            }

            override fun close() {
                did += "close"
            }

            override fun recommend() {
                did += "recommend"
            }

            override fun answer() {
                did += "answer"
            }

            override fun back() {
                did += "back"
            }
        }

    private val draft = TextFieldState()

    private fun show(state: QuestionsUiState) = compose.setContent { QuestionsScreen("keeper", state, draft, actions) }

    private fun SemanticsNodeInteraction.layout(): TextLayoutResult {
        val results = mutableListOf<TextLayoutResult>()
        val laidOut =
            fetchSemanticsNode()
                .config
                .getOrNull(SemanticsActions.GetTextLayoutResult)
                ?.action
                ?.invoke(results)
        assertEquals(true, laidOut)
        return results.single()
    }

    @Test
    fun `each entry is one row, the long one cut, and a tap opens it`() {
        show(QuestionsUiState(board = BOARD))
        compose.onNodeWithText("Questions of keeper").assertExists()
        val long = compose.onNodeWithText("F3  bee api-fix · Should the bee", substring = true)
        assertEquals(1, long.layout().lineCount)
        assertTrue("the long question is cut, not wrapped", long.layout().isLineEllipsized(0))
        compose.onNodeWithText("F1  May the bee push? · → Yes, push.").assertExists()
        compose.onNodeWithText("A2  Is the release out? · → Not yet: the tests run.").assertExists()
        long.performClick()
        compose.onNodeWithText("A2", substring = true).performClick()
        assertEquals(listOf<Any>(Entry.Question(3u), Entry.Reply(2u)), did)
    }

    @Test
    fun `an open question opens whole, with its recommendation and a field to answer`() {
        show(QuestionsUiState(board = BOARD, opened = Entry.Question(3u)))
        compose.onNodeWithText("F3 · open").assertExists()
        compose.onNodeWithText(LONG).assertExists()
        compose.onNodeWithText("Recommended: Keep it until Friday.").assertExists()
        compose.onNodeWithText("About F1").assertExists()
        compose.onNodeWithText("Send").assertIsNotEnabled()
        compose.onNodeWithText("Take the recommendation").performScrollTo().performClick()
        compose.onNodeWithText("Your answer").performScrollTo().performTextInput("Keep it.")
        compose.onNodeWithText("Send").assertIsEnabled().performClick()
        compose.onNodeWithText("Close").performClick()
        assertEquals(listOf<Any>("recommend", "answer", "close"), did)
    }

    @Test
    fun `an answered question shows the answer and where it came from, with no field`() {
        show(QuestionsUiState(board = BOARD, opened = Entry.Question(1u)))
        compose.onNodeWithText("F1 · answered").assertExists()
        compose.onNodeWithText("from Pixel", substring = true).assertExists()
        compose.onNodeWithText("Yes, push.").assertExists()
        compose.onNodeWithText("Your answer").assertDoesNotExist()
        compose.onNodeWithText("Send").assertDoesNotExist()
    }

    @Test
    fun `the keeper's answer opens whole, read only`() {
        show(QuestionsUiState(board = BOARD, opened = Entry.Reply(2u)))
        compose.onNodeWithText("Is the release out?").assertExists()
        compose.onNodeWithText("Not yet: the tests run.").assertExists()
        compose.onNodeWithText("Send").assertDoesNotExist()
    }

    @Test
    fun `a refused answer says why in the dialog`() {
        show(
            QuestionsUiState(
                board = BOARD,
                opened = Entry.Question(3u),
                sendProblem = Problem.Server(409, "F3 was answered meanwhile"),
            ),
        )
        compose.onNodeWithText("F3 was answered meanwhile", substring = true).assertExists()
    }

    @Test
    fun `a machine without the board says its imkr is too old`() {
        show(QuestionsUiState(readProblem = Problem.Server(404, "not found")))
        compose.onNodeWithText("The imkr on this machine is too old for questions: update it there.").assertExists()
    }
}
