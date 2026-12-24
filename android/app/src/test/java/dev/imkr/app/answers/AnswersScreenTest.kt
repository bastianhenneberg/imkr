package dev.imkr.app.answers

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.text.LinkAnnotation
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class AnswersScreenTest {
    @get:Rule val compose = createComposeRule()

    private val did = mutableListOf<String>()

    private val actions =
        object : AnswersActions {
            override fun refresh() {
                did += "refresh"
            }

            override fun open(id: UInt) {
                did += "open $id"
            }

            override fun close() {
                did += "close"
            }

            override fun reply() {
                did += "reply"
            }

            override fun back() {
                did += "back"
            }
        }

    private fun show(
        state: AnswersUiState,
        draft: String = "",
    ) = compose.setContent { AnswersScreen("hive", state, TextFieldState(draft), actions) }

    @Test
    fun `the list shows question and beginning, and a tap opens that answer`() {
        show(AnswersUiState(listOf(RELEASE, SHORT)))
        compose.onNodeWithText("Answers of hive").assertExists()
        compose.onNodeWithText("Leaflet.", substring = true).assertExists()
        // Without the marks it was written with, the question's line break folded.
        compose.onNodeWithText("Release 0.22 Two of three bees", substring = true).assertExists()
        compose
            .onNodeWithText("what is still missing?", substring = true)
            .performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(listOf("open 12"), did)
    }

    @Test
    fun `an answer whole, its table as cards with the columns' names, and the reply sent`() {
        show(AnswersUiState(listOf(RELEASE), opened = 12u), draft = "Release it")
        compose.onNodeWithText("Your question:").assertExists()
        compose.onNodeWithText("Release 0.22").assertExists()
        compose.onNodeWithText("Missing: tests on the Mac").performScrollTo().assertExists()
        compose.onNodeWithContentDescription("Send").performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithContentDescription("Back").performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(listOf("reply", "close"), did)
    }

    @Test
    fun `nothing written, nothing to send`() {
        show(AnswersUiState(listOf(RELEASE), opened = 12u, sent = true))
        compose.onNodeWithContentDescription("Send").assertIsNotEnabled()
        compose.onNodeWithText("Sent. What the keeper answers comes as a new entry.").assertExists()
    }

    @Test
    fun `no answers yet says so, but not before they were read`() {
        show(AnswersUiState(emptyList()))
        compose.onNodeWithText("Nothing here yet.", substring = true).assertExists()
    }

    @Test
    fun `a link keeps its address and code its text`() {
        val run = span("the run", link = "https://example.org/run")
        val text = styled(listOf(span("see "), run, span("x", code = true)))
        assertEquals("see the runx", text.text)
        val link = text.getLinkAnnotations(0, text.length).single()
        assertEquals("https://example.org/run", (link.item as LinkAnnotation.Url).url)
        assertEquals("the run", text.substring(link.start, link.end))
    }

    @Test
    fun `back in the list leaves the answers`() {
        show(AnswersUiState())
        compose.onNodeWithText("Nothing here yet.", substring = true).assertDoesNotExist()
        compose.onNodeWithContentDescription("Back").performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(listOf("back"), did)
    }
}
