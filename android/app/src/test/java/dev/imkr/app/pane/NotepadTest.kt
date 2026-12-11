package dev.imkr.app.pane

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasProgressBarRangeInfo
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import dev.imkr.app.core.Problem
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.PaneNote

@RunWith(RobolectricTestRunner::class)
class NotepadTest {
    @get:Rule val compose = createComposeRule()

    private val asked = mutableListOf<String>()

    private val actions =
        object : NotesActions {
            override fun add() {
                asked += "add"
            }

            override fun send(index: Int) {
                asked += "send $index"
            }

            override fun remove(index: Int) {
                asked += "remove $index"
            }

            override fun close() {
                asked += "close"
            }
        }

    private fun show(
        state: NotesUiState,
        draft: String = "",
    ) {
        compose.setContent { NotepadContent(state, TextFieldState(draft), actions) }
    }

    @Test
    fun `an empty notepad says so, and an empty note cannot be added`() {
        show(NotesUiState(notes = emptyList()))
        compose.onNodeWithText("No notes yet.").assertExists()
        compose.onNodeWithText("Add").assertIsNotEnabled()
    }

    @Test
    fun `a written note is added`() {
        show(NotesUiState(notes = emptyList()), draft = "check the logs")
        compose.onNodeWithText("Add").assertIsEnabled().performClick()
        assertEquals(listOf("add"), asked)
    }

    @Test
    fun `a waiting note is handed over or removed, one handed over only removed`() {
        show(NotesUiState(notes = listOf(PaneNote("run the tests", false), PaneNote("old idea", true))))
        compose.onNodeWithText("No notes yet.").assertDoesNotExist()
        compose.onAllNodesWithContentDescription("Hand to the agent").assertCountEquals(1)
        compose.onAllNodesWithContentDescription("Copy").assertCountEquals(2)
        compose.onAllNodesWithContentDescription("Hand to the agent")[0].performClick()
        compose.onAllNodesWithContentDescription("Remove")[1].performClick()
        assertEquals(listOf("send 0", "remove 1"), asked)
    }

    @Test
    fun `while an edit is on its way nothing else is sent`() {
        show(NotesUiState(notes = listOf(PaneNote("run the tests", false)), busy = true), draft = "more")
        compose.onAllNodesWithContentDescription("Hand to the agent")[0].assertIsNotEnabled()
        compose.onAllNodesWithContentDescription("Remove")[0].assertIsNotEnabled()
        compose.onNodeWithText("Add").assertIsNotEnabled()
    }

    @Test
    fun `while it is read for the first time, it says so`() {
        show(NotesUiState())
        compose.onNode(hasProgressBarRangeInfo(ProgressBarRangeInfo.Indeterminate)).assertExists()
    }

    @Test
    fun `an older machine says it is too old, nothing turns and nothing can be written`() {
        show(NotesUiState(problem = Problem.TooOld))
        compose.onNodeWithText("The imkr on the machine is too old for this: update it there.").assertExists()
        compose.onNode(hasProgressBarRangeInfo(ProgressBarRangeInfo.Indeterminate)).assertDoesNotExist()
        compose.onNodeWithText("Add").assertDoesNotExist()
    }

    @Test
    fun `a machine out of reach stops the turning, and the note can still be written`() {
        show(NotesUiState(problem = Problem.Unreachable("100.64.1.2", 4658, "no answer in time")))
        compose.onNode(hasProgressBarRangeInfo(ProgressBarRangeInfo.Indeterminate)).assertDoesNotExist()
        compose.onNodeWithText("Add").assertExists()
    }
}
