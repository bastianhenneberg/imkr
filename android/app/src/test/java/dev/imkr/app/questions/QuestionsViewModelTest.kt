@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.questions

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException

class QuestionsViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient().apply { board = { BOARD } }

    private fun viewModel(open: UInt? = null) = QuestionsViewModel(client, main.dispatcher, "laptop", "keeper", open)

    @Test
    fun `reads the board, and opens the question a notification names`() =
        runTest(main.dispatcher) {
            val vm = viewModel(open = 3u)
            advanceUntilIdle()
            assertEquals(BOARD, vm.state.value.board)
            assertEquals(OPEN, vm.state.value.question)
            vm.open(Entry.Reply(2u))
            assertEquals(REPLY, vm.state.value.reply)
            assertNull(vm.state.value.question)
            vm.close()
            assertNull(vm.state.value.opened)
        }

    @Test
    fun `an answer goes word for word, once, and the board is read again`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            vm.open(Entry.Question(3u))
            val words = """  Keep it; "until" Friday,
then delete it.  """
            vm.draft.setTextAndPlaceCursorAtEnd(words)
            var reads = 0
            client.board = {
                reads++
                BOARD.copy(open = emptyList(), answered = listOf(OPEN.copy(open = false, answer = words), ANSWERED))
            }
            vm.answer()
            vm.answer()
            advanceUntilIdle()
            assertEquals(listOf(listOf<Any?>("laptop", "keeper", 3u, words)), client.answered)
            assertNull(vm.state.value.opened)
            assertEquals("", vm.draft.text.toString())
            assertEquals(1, reads)
        }

    @Test
    fun `the recommendation goes into the draft, not to the machine`() =
        runTest(main.dispatcher) {
            val vm = viewModel(open = 3u)
            advanceUntilIdle()
            vm.recommend()
            assertEquals("Keep it until Friday.", vm.draft.text.toString())
            assertEquals(emptyList<List<Any?>>(), client.answered)
        }

    @Test
    fun `answered meanwhile, the answer is refused and the draft kept`() =
        runTest(main.dispatcher) {
            val vm = viewModel(open = 3u)
            advanceUntilIdle()
            vm.draft.setTextAndPlaceCursorAtEnd("Delete it.")
            client.answering = { throw ClientException.Server(409u, "F3 was answered meanwhile") }
            val answered = OPEN.copy(open = false, answer = "Keep it.")
            client.board = { BOARD.copy(open = emptyList(), answered = listOf(answered)) }
            vm.answer()
            advanceUntilIdle()
            assertEquals(Problem.Server(409, "F3 was answered meanwhile"), vm.state.value.sendProblem)
            assertEquals("Delete it.", vm.draft.text.toString())
            // Still open in the dialog, now with the answer that counts, and no field.
            val question = vm.state.value.question
            assertEquals("Keep it.", question?.answer)
            assertEquals(false, question?.open)
            vm.answer()
            advanceUntilIdle()
            assertEquals(1, client.answered.size)
        }

    @Test
    fun `nothing is sent blank, or for a question that is not open`() =
        runTest(main.dispatcher) {
            val vm = viewModel(open = 3u)
            advanceUntilIdle()
            vm.draft.setTextAndPlaceCursorAtEnd(" \n ")
            vm.answer()
            vm.open(Entry.Question(1u))
            vm.draft.setTextAndPlaceCursorAtEnd("Again.")
            vm.answer()
            advanceUntilIdle()
            assertEquals(emptyList<List<Any?>>(), client.answered)
        }

    @Test
    fun `a machine that does not know the device any more unpairs`() =
        runTest(main.dispatcher) {
            client.board = { throw ClientException.NotPaired() }
            val vm = viewModel()
            advanceUntilIdle()
            assertTrue(vm.state.value.unpaired)
            assertEquals(Problem.NotPaired, vm.state.value.readProblem)
        }
}
