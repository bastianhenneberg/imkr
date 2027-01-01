@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.imkr.app.DICTATION_BYTES
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeDrafts
import dev.imkr.app.FakeMicrophone
import dev.imkr.app.FakePhoneSizeStore
import dev.imkr.app.FakeTalkChoice
import dev.imkr.app.FakeWatch
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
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
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import kotlin.time.Duration.Companion.seconds

class PaneViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val at = PaneAddress("laptop", "work", 3u)

    private val sizes = FakePhoneSizeStore()

    /** Where the calls after the screen run: on the test's clock too. */
    private val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)

    /** A machine too old to watch: these tests read, as before. */
    private val client = FakeClient().apply { watching = { it.updates.put(FakeWatch.TOO_OLD) } }

    private val drafts = FakeDrafts()

    private fun viewModel() =
        PaneViewModel(
            client,
            main.dispatcher,
            at,
            OnThePhone(sizes, FakeMicrophone(), DICTATION_BYTES, SavedStateHandle(), drafts, FakeTalkChoice()),
            leaving,
            pollEvery = 2.seconds,
        )

    private val phone = PaneFit(48u, 40u)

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
    fun `typed straight in, the keys go on in their order, gathered for a moment`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.typist.type(listOf(Typed.Text("l")))
            vm.typist.type(listOf(Typed.Text("x"), Typed.Keys(listOf(PaneKey.BACKSPACE))))
            vm.typist.type(listOf(Typed.Text("s"), Typed.Keys(listOf(PaneKey.ENTER))))
            runCurrent()
            assertTrue("gathered first", client.inOrder.isEmpty())
            advanceTimeBy(BATCH_MS + 1)
            assertEquals(
                listOf<Any>("lx", listOf(PaneKey.BACKSPACE), "s", listOf(PaneKey.ENTER)),
                client.inOrder,
            )
            // As text, without an Enter of its own, to this pane.
            assertEquals(listOf<Any?>("laptop", "work", 3uL, "lx", false), client.sent.first())
            assertEquals(listOf<Any?>("laptop", "work", 3uL, listOf(PaneKey.BACKSPACE)), client.keyed.first())
        }

    @Test
    fun `typed straight in while a key is typed, nothing is dropped`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.key(PaneKey.ESC)
            vm.typist.type(listOf(Typed.Text("q")))
            advanceTimeBy(BATCH_MS + 1)
            assertEquals(listOf<Any>(listOf(PaneKey.ESC), "q"), client.inOrder)
        }

    @Test
    fun `what is typed in the conversation says that no dialog is seen, also once the terminal shows again`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.key(PaneKey.ENTER)
            runCurrent()
            vm.view.talk(true)
            runCurrent()
            vm.key(PaneKey.ENTER)
            runCurrent()
            vm.draft.setTextAndPlaceCursorAtEnd("yes")
            vm.send(enter = true)
            vm.view.talk(false)
            runCurrent()
            assertEquals(listOf(false, true, true), client.saidNoDialog)
            vm.view.talk(true)
            vm.typist.type(listOf(Typed.Keys(listOf(PaneKey.ENTER))))
            vm.view.talk(false)
            advanceTimeBy(BATCH_MS + 1)
            vm.typist.type(listOf(Typed.Text("1")))
            advanceTimeBy(BATCH_MS + 1)
            assertEquals(listOf(false, true, true, true, false), client.saidNoDialog)
        }

    @Test
    fun `a failed batch drops the rest of it, says why, and the next goes on`() =
        runTest(main.dispatcher) {
            client.typing = { throw unreachable }
            val vm = viewModel()
            look(vm)
            vm.typist.type(listOf(Typed.Text("rm"), Typed.Keys(listOf(PaneKey.ENTER))))
            advanceTimeBy(BATCH_MS + 1)
            assertEquals(listOf<Any>("rm"), client.inOrder)
            assertEquals(Problem.Unreachable("100.64.1.2", 7681, "no answer in time"), vm.state.value.sendProblem)
            client.typing = {}
            vm.typist.type(listOf(Typed.Text("ls")))
            advanceTimeBy(BATCH_MS + 1)
            assertEquals(listOf<Any>("rm", "ls"), client.inOrder)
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
    fun `a machine too old for Clear says so, the pane stays as it was`() =
        runTest(main.dispatcher) {
            client.typing = { throw ClientException.TooOld() }
            val vm = viewModel()
            look(vm)
            vm.key(PaneKey.CTRL_L)
            runCurrent()
            assertEquals(listOf<Any?>("laptop", "work", 3uL, listOf(PaneKey.CTRL_L)), client.keyed.single())
            assertEquals(Problem.TooOld, vm.state.value.sendProblem)
            assertFalse(vm.state.value.sending)
            assertEquals("$ ls\nREADME.md\n$ ", vm.state.value.text)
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
        main.dispatcher.scheduler.advanceUntilIdle()
        assertTrue(client.closed)
        // Never given the phone's size: nothing to give back.
        assertTrue(client.released.isEmpty())
    }

    @Test
    fun `with phone size every read asks for the size the screen fits, the new one at once`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            assertTrue(vm.state.value.phoneSize)
            // Not measured yet: read at the pane's own size.
            assertEquals(listOf<PaneFit?>(null), client.fits)
            vm.fit(phone)
            runCurrent()
            assertEquals(phone, client.fits.last())
            advanceTimeBy(2.seconds + 1.seconds / 1000)
            assertEquals(listOf(null, phone, phone), client.fits)
            // Turned: read at once with the new size; the same size again asks nothing.
            vm.fit(PaneFit(90u, 20u))
            runCurrent()
            vm.fit(PaneFit(90u, 20u))
            runCurrent()
            assertEquals(listOf(null, phone, phone, PaneFit(90u, 20u)), client.fits)
            assertTrue(client.released.isEmpty())
        }

    @Test
    fun `without phone size the pane is read at its own size`() =
        runTest(main.dispatcher) {
            sizes.on = false
            val vm = viewModel()
            look(vm)
            vm.fit(phone)
            advanceTimeBy(2.seconds + 1.seconds / 1000)
            assertFalse(vm.state.value.phoneSize)
            assertEquals(listOf<PaneFit?>(null, null), client.fits)
        }

    @Test
    fun `switching phone size off gives the pane back, is kept, and on again asks at once`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.fit(phone)
            runCurrent()
            vm.phoneSize(false)
            runCurrent()
            assertEquals(listOf<Any?>("laptop", "work", 3uL, false), client.released.single())
            assertFalse(sizes.on)
            assertFalse(vm.state.value.phoneSize)
            assertEquals(null, client.fits.last())
            vm.phoneSize(true)
            runCurrent()
            assertTrue(sizes.on)
            assertEquals(phone, client.fits.last())
            assertEquals(1, client.released.size)
        }

    @Test
    fun `when nobody looks any more the pane gets its own size back`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            val looking = backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { } }
            runCurrent()
            vm.fit(phone)
            runCurrent()
            looking.cancel()
            // Reading goes on a moment, for a rotation.
            advanceTimeBy(4.seconds)
            assertTrue(client.released.isEmpty())
            advanceTimeBy(2.seconds)
            assertEquals(listOf<Any?>("laptop", "work", 3uL, false), client.released.single())
        }

    @Test
    fun `leaving the screen gives the pane back before the client closes`() {
        val store = ViewModelStore()
        val vm = ViewModelProvider.create(store, viewModelFactory { initializer { viewModel() } })[PaneViewModel::class]
        val scope = CoroutineScope(main.dispatcher)
        scope.launch { vm.state.collect { } }
        main.dispatcher.scheduler.runCurrent()
        vm.fit(phone)
        main.dispatcher.scheduler.runCurrent()
        assertEquals(phone, client.fits.last())
        store.clear()
        main.dispatcher.scheduler.advanceUntilIdle()
        assertEquals(listOf<Any?>("laptop", "work", 3uL, false), client.released.single())
        assertTrue(client.closed)
        scope.cancel()
    }

    @Test
    fun `turns of the wheel asked for meanwhile go as one, and the way back is counted`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.wheel.turn(1)
            vm.wheel.turn(2)
            vm.wheel.turn(3)
            runCurrent()
            assertEquals(listOf<Any?>("laptop", "work", 3uL, 6), client.scrolled.single())
            assertEquals(6, vm.state.value.scrolledBack)
            vm.wheel.turn(-2)
            runCurrent()
            assertEquals(4, vm.state.value.scrolledBack)
            // Twice the way back and five more: Claude Code goes further up than down on a burst.
            vm.wheel.toEnd()
            runCurrent()
            assertEquals(-13, client.scrolled.last()[3])
            assertEquals(0, vm.state.value.scrolledBack)
            // At the end already: nothing to turn.
            vm.wheel.toEnd()
            runCurrent()
            assertEquals(3, client.scrolled.size)
        }

    @Test
    fun `a program that does not take the wheel is not counted as scrolled`() =
        runTest(main.dispatcher) {
            client.scrolling = { false }
            val vm = viewModel()
            look(vm)
            vm.wheel.turn(5)
            runCurrent()
            assertEquals(1, client.scrolled.size)
            assertEquals(0, vm.state.value.scrolledBack)
            assertNull(vm.state.value.scrollProblem)
        }

    @Test
    fun `a machine too old to scroll says so, the rest goes on`() =
        runTest(main.dispatcher) {
            client.scrolling = { throw ClientException.TooOld() }
            val vm = viewModel()
            look(vm)
            vm.wheel.turn(2)
            runCurrent()
            assertEquals(Problem.TooOld, vm.state.value.scrollProblem)
            assertEquals(0, vm.state.value.scrolledBack)
            assertEquals("$ ls\nREADME.md\n$ ", vm.state.value.text)
            client.scrolling = { true }
            vm.wheel.turn(1)
            runCurrent()
            assertNull(vm.state.value.scrollProblem)
            assertEquals(1, vm.state.value.scrolledBack)
        }
}
