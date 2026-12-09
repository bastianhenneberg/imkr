@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.PaneKey
import kotlin.time.Duration.Companion.seconds

class PaneViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient()
    private val at = PaneAddress("laptop", "work", 3u)

    private fun viewModel() = PaneViewModel(client, main.dispatcher, at, pollEvery = 2.seconds)

    /** Looks at the screen's state, as a visible screen does. */
    private fun TestScope.look(vm: PaneViewModel) {
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { } }
        runCurrent()
    }

    private val unreachable = ClientException.Unreachable("100.64.1.2", 7681u, "no answer in time")

    @Test
    fun `reads the pane, without the empty rows below`() =
        runTest(main.dispatcher) {
            client.screen = { listOf("$ ls", "README.md", "$ ", "", "   ", "").joinToString("\n") }
            val vm = viewModel()
            look(vm)
            assertEquals("$ ls\nREADME.md\n$ ", vm.state.value.text)
            assertEquals(listOf<Any?>("laptop", "work", 3uL), client.reads.single())
        }

    @Test
    fun `reads again every two seconds while looked at, and not before`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            assertEquals(0, client.reads.size)
            look(vm)
            assertEquals(1, client.reads.size)
            advanceTimeBy(2.seconds + 1.seconds / 1000)
            assertEquals(2, client.reads.size)
        }

    @Test
    fun `send types the draft with Enter, clears it and reads at once`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.draft.setTextAndPlaceCursorAtEnd("git status")
            vm.send(enter = true)
            runCurrent()
            assertEquals(listOf<Any?>("laptop", "work", 3uL, "git status", true), client.sent.single())
            assertEquals("", vm.draft.text.toString())
            assertEquals(2, client.reads.size)
            assertFalse(vm.state.value.sending)
        }

    @Test
    fun `type sends without Enter`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.draft.setTextAndPlaceCursorAtEnd("y")
            vm.send(enter = false)
            runCurrent()
            assertEquals(false, client.sent.single()[4])
        }

    @Test
    fun `an empty draft sends nothing`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.send(enter = true)
            runCurrent()
            assertTrue(client.sent.isEmpty())
        }

    @Test
    fun `a failed send keeps the draft and says why`() =
        runTest(main.dispatcher) {
            client.typing = { throw unreachable }
            val vm = viewModel()
            look(vm)
            vm.draft.setTextAndPlaceCursorAtEnd("make test")
            vm.send(enter = true)
            runCurrent()
            assertEquals("make test", vm.draft.text.toString())
            assertEquals(Problem.Unreachable("100.64.1.2", 7681, "no answer in time"), vm.state.value.sendProblem)
            // The next one that works clears it.
            client.typing = {}
            vm.send(enter = true)
            runCurrent()
            assertNull(vm.state.value.sendProblem)
        }

    @Test
    fun `keys go one per tap, and a tap while typing is dropped`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.key(PaneKey.CTRL_C)
            // The first call has not run yet: the second tap is dropped, not queued.
            vm.key(PaneKey.UP)
            runCurrent()
            assertEquals(listOf<Any?>("laptop", "work", 3uL, listOf(PaneKey.CTRL_C)), client.keyed.single())
            assertFalse(vm.state.value.sending)
            vm.key(PaneKey.UP)
            runCurrent()
            assertEquals(2, client.keyed.size)
        }

    @Test
    fun `a failed read keeps the text and says why`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            client.screen = { throw unreachable }
            advanceTimeBy(2.seconds + 1.seconds / 1000)
            assertEquals("$ ls\nREADME.md\n$ ", vm.state.value.text)
            assertEquals(Problem.Unreachable("100.64.1.2", 7681, "no answer in time"), vm.state.value.readProblem)
        }

    @Test
    fun `a revoked device stops reading and says unpaired`() =
        runTest(main.dispatcher) {
            client.screen = { throw ClientException.NotPaired() }
            val vm = viewModel()
            look(vm)
            assertTrue(vm.state.value.unpaired)
            advanceTimeBy(10.seconds)
            assertEquals(1, client.reads.size)
        }

    @Test
    fun `a revoked device while typing says unpaired`() =
        runTest(main.dispatcher) {
            client.typing = { throw ClientException.NotPaired() }
            val vm = viewModel()
            look(vm)
            vm.key(PaneKey.ESC)
            runCurrent()
            assertTrue(vm.state.value.unpaired)
        }

    @Test
    fun `the client closes with the screen`() {
        val store = ViewModelStore()
        ViewModelProvider.create(store, viewModelFactory { initializer { viewModel() } })[PaneViewModel::class]
        store.clear()
        assertTrue(client.closed)
    }
}
