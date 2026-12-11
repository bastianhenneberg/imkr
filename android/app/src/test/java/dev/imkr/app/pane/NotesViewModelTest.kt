@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.NotepadEdit
import uniffi.imkr_mobile.PaneNote

class NotesViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client =
        FakeClient().apply {
            notes += PaneNote("run the tests", false)
            notes += PaneNote("old idea", true)
        }

    private fun viewModel() = NotesViewModel(client, main.dispatcher, PaneAddress("laptop", "site", 3u))

    @Test
    fun `reads the notepad when the pane opens, and counts what waits`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            assertEquals(listOf<NotepadEdit?>(null), client.edits)
            assertEquals(client.notes, vm.state.value.notes)
            assertEquals(1, vm.state.value.open)
        }

    @Test
    fun `a note added at the computer is read when the machine counts it`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            vm.counted(1)
            advanceUntilIdle()
            assertEquals(1, client.edits.size)
            client.notes += PaneNote("from the computer", false)
            vm.counted(2)
            advanceUntilIdle()
            assertEquals(2, client.edits.size)
            assertEquals(2, vm.state.value.open)
        }

    @Test
    fun `a note is added trimmed, and the field is emptied`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            vm.draft.setTextAndPlaceCursorAtEnd("  check the logs \n")
            vm.add()
            advanceUntilIdle()
            assertEquals(NotepadEdit.Add("check the logs"), client.edits.last())
            assertEquals("", vm.draft.text.toString())
            assertEquals(2, vm.state.value.open)
        }

    @Test
    fun `a blank note is not sent`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            vm.draft.setTextAndPlaceCursorAtEnd("   ")
            vm.add()
            advanceUntilIdle()
            assertEquals(1, client.edits.size)
        }

    @Test
    fun `a note is handed over and removed by its place and its text`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            vm.send(0)
            advanceUntilIdle()
            vm.remove(1)
            advanceUntilIdle()
            assertEquals(
                listOf(NotepadEdit.Send(0u, "run the tests"), NotepadEdit.Remove(1u, "old idea")),
                client.edits.drop(1),
            )
            assertEquals(listOf(PaneNote("run the tests", true)), vm.state.value.notes)
            assertEquals(0, vm.state.value.open)
        }

    @Test
    fun `refused because the notepad changed, it is shown as it is now`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            advanceUntilIdle()
            client.noting = { edit ->
                if (edit != null) {
                    client.notes.removeAt(0)
                    throw ClientException.Server(400u, "that note is no longer there")
                }
            }
            vm.send(0)
            advanceUntilIdle()
            assertEquals(listOf(PaneNote("old idea", true)), vm.state.value.notes)
            assertTrue(vm.state.value.problem is Problem.Server)
            assertFalse(vm.state.value.busy)
        }

    @Test
    fun `an older machine says so, and what was typed stays`() =
        runTest(main.dispatcher) {
            client.noting = { throw ClientException.TooOld() }
            val vm = viewModel()
            advanceUntilIdle()
            assertEquals(Problem.TooOld, vm.state.value.problem)
            assertEquals(null, vm.state.value.notes)
            vm.draft.setTextAndPlaceCursorAtEnd("check the logs")
            vm.add()
            advanceUntilIdle()
            assertEquals("check the logs", vm.draft.text.toString())
        }

    @Test
    fun `a revoked device is sent to pair again`() =
        runTest(main.dispatcher) {
            client.noting = { throw ClientException.NotPaired() }
            val vm = viewModel()
            advanceUntilIdle()
            assertTrue(vm.state.value.unpaired)
        }
}
