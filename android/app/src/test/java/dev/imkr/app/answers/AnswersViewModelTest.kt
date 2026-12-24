@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.answers

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException

class AnswersViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient().apply { keeperAnswers = { listOf(RELEASE, SHORT) } }

    private fun viewModel() = AnswersViewModel(client, main.dispatcher, "laptop", "keeper")

    @Test
    fun `a reply goes word for word to the answer shown, once`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            assertEquals(listOf(RELEASE, SHORT), vm.state.value.answers)
            vm.open(12u)
            assertEquals(RELEASE, vm.state.value.answer)
            val words = """Yes; "release" it,
please."""
            vm.draft.setTextAndPlaceCursorAtEnd(words)
            vm.reply()
            vm.reply()
            advanceUntilIdle()
            assertEquals(listOf(listOf<Any?>("laptop", "keeper", 12u, words)), client.replies)
            assertTrue(vm.state.value.sent)
            assertEquals("", vm.draft.text.toString())
            // Still on the answer: it may take another word.
            assertEquals(RELEASE, vm.state.value.answer)
        }

    @Test
    fun `a reply that does not arrive keeps the draft, and goes with its answer`() =
        runTest(main.dispatcher) {
            client.replying = { throw ClientException.Server(502u, "no keeper there") }
            val vm = viewModel()
            advanceUntilIdle()
            vm.open(12u)
            vm.draft.setTextAndPlaceCursorAtEnd("Go")
            vm.reply()
            advanceUntilIdle()
            assertEquals(Problem.Server(502, "no keeper there"), vm.state.value.sendProblem)
            assertFalse(vm.state.value.sent)
            assertEquals("Go", vm.draft.text.toString())
            vm.close()
            vm.open(11u)
            assertEquals("", vm.draft.text.toString())
            assertNull(vm.state.value.sendProblem)
        }

    @Test
    fun `answers read once stay on screen when a later read fails`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            client.keeperAnswers = { throw ClientException.TooOld() }
            vm.refresh()
            advanceUntilIdle()
            assertEquals(listOf(RELEASE, SHORT), vm.state.value.answers)
            assertEquals(Problem.TooOld, vm.state.value.readProblem)
            client.keeperAnswers = { throw ClientException.NotPaired() }
            vm.refresh()
            advanceUntilIdle()
            assertTrue(vm.state.value.unpaired)
        }
}
