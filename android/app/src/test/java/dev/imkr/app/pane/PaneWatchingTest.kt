@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import androidx.lifecycle.SavedStateHandle
import dev.imkr.app.DICTATION_BYTES
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeDrafts
import dev.imkr.app.FakeMicrophone
import dev.imkr.app.FakePhoneSizeStore
import dev.imkr.app.FakeTalkChoice
import dev.imkr.app.FakeWatch
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneScreen
import uniffi.imkr_mobile.PaneUpdate
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds

/** A pane watched live: what the machine sends shows at once, nothing is read. */
class PaneWatchingTest {
    @get:Rule val main = MainDispatcherRule()

    private val at = PaneAddress("laptop", "work", 3u)
    private val sizes = FakePhoneSizeStore()
    private val talks = FakeTalkChoice()
    private val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)
    private val phone = PaneFit(48u, 40u)

    private val client = FakeClient()
    private val watches get() = client.watches
    private var script: (FakeWatch) -> Unit
        get() = client.watching
        set(value) {
            client.watching = value
        }

    /** Where the core's blocking calls run when a watch waits, as on Dispatchers.IO. */
    private val thread = Executors.newSingleThreadExecutor()

    /**
     * A watch still waiting on the [thread] resumes the view model's coroutine
     * on Dispatchers.Main when it is interrupted. Waiting for that here, while
     * [main] is still set, keeps it out of the next test: after resetMain it
     * would fail there ("Dispatchers.Main was accessed …").
     */
    @After
    fun stopThread() {
        thread.shutdownNow()
        assertTrue("the watch thread did not stop", thread.awaitTermination(STOP_SECONDS, TimeUnit.SECONDS))
    }

    private fun viewModel(io: CoroutineDispatcher = main.dispatcher) =
        PaneViewModel(
            client,
            io,
            at,
            OnThePhone(sizes, FakeMicrophone(), DICTATION_BYTES, SavedStateHandle(), FakeDrafts(), talks),
            leaving,
            pollEvery = 2.seconds,
        )

    private fun TestScope.look(vm: PaneViewModel) =
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { } }.also { runCurrent() }

    private fun screen(text: String): () -> PaneUpdate? = { PaneUpdate.Screen(PaneScreen(text, emptyList())) }

    /** Lets the test's coroutines and the [thread] run until [done], for at most a few seconds. */
    private fun TestScope.until(done: () -> Boolean) {
        repeat(ROUNDS) {
            runCurrent()
            if (done()) return
            Thread.sleep(PAUSE_MS)
        }
        runCurrent()
        assertTrue("not in time", done())
    }

    @Test
    fun `each screen the machine sends shows, and nothing is read`() =
        runTest(main.dispatcher) {
            script = {
                // Empty rows below the last line are not shown.
                it.updates.put(screen(listOf("✻ Working", "> ", "", "").joinToString("\n")))
                it.updates.put(screen("✶ Working\n> "))
            }
            val vm = viewModel()
            val shown = mutableListOf<String?>()
            backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { shown += it.text } }
            runCurrent()
            assertEquals(listOf(null, "✻ Working\n> ", "✶ Working\n> "), shown.take(3))
            assertTrue(client.reads.isEmpty())
            assertEquals(null, watches.first().fit)
            assertTrue(watches.first().closed)
        }

    /**
     * The cursor comes with the screen; the empty rows down to it stay, those
     * below it go: a shell after `clear` has its prompt on an empty screen.
     */
    @Test
    fun `the cursor shows where typing goes, its empty row kept`() =
        runTest(main.dispatcher) {
            val text = listOf("$ ls", "a  b", "", "", "").joinToString("\n")
            // The cursor on the fourth line, empty, two blanks into it: shown down to there.
            val kept = listOf("$ ls", "a  b", "", "").joinToString("\n")
            val cursor = PaneCursor(kept.length.toUInt(), 2u)
            val prompt = listOf("$ ls", "a  b", "$ ").joinToString("\n")
            script = {
                it.updates.put { PaneUpdate.Screen(PaneScreen(text, emptyList(), cursor)) }
                it.updates.put { PaneUpdate.Screen(PaneScreen(prompt, emptyList(), null)) }
            }
            val vm = viewModel()
            val shown = mutableListOf<PaneUiState>()
            backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { shown += it } }
            runCurrent()
            assertEquals(kept, shown[1].text)
            assertEquals(cursor, shown[1].cursor)
            // A program that hides it (Claude Code draws its own): none.
            assertEquals(prompt, shown[2].text)
            assertEquals(null, shown[2].cursor)
        }

    @Test
    fun `a problem while watching keeps the text and says it, the next screen clears it`() =
        runTest(main.dispatcher) {
            script = {
                it.updates.put(screen("$ "))
                it.updates.put { PaneUpdate.Problem("session work does not run") }
            }
            val vm = viewModel()
            look(vm)
            assertEquals("$ ", vm.state.value.text)
            assertEquals(Problem.Server(409, "session work does not run"), vm.state.value.readProblem)
            script = { it.updates.put(screen("$ ls")) }
            // Watching ended (the fake has no more): again after a while.
            advanceTimeBy(2.seconds + 1.seconds / 1000)
            assertEquals("$ ls", vm.state.value.text)
            assertEquals(null, vm.state.value.readProblem)
        }

    @Test
    fun `an older machine is read instead, at once and from then on`() =
        runTest(main.dispatcher) {
            script = { it.updates.put(FakeWatch.TOO_OLD) }
            val vm = viewModel()
            look(vm)
            assertEquals("$ ls\nREADME.md\n$ ", vm.state.value.text)
            assertEquals(1, client.reads.size)
            advanceTimeBy(4.seconds + 1.seconds / 1000)
            assertEquals(3, client.reads.size)
            assertEquals(1, watches.size)
            assertEquals(null, vm.state.value.readProblem)
        }

    @Test
    fun `a revoked device while watching says unpaired and stops`() =
        runTest(main.dispatcher) {
            script = { it.updates.put { throw ClientException.NotPaired() } }
            val vm = viewModel()
            look(vm)
            assertTrue(vm.state.value.unpaired)
            advanceTimeBy(10.seconds)
            assertEquals(1, watches.size)
            assertTrue(client.reads.isEmpty())
        }

    @Test
    fun `a failed watch says why and tries again after a while`() =
        runTest(main.dispatcher) {
            script = { it.updates.put { throw ClientException.Unreachable("100.64.1.2", 7681u, "no answer in time") } }
            val vm = viewModel()
            look(vm)
            assertEquals(Problem.Unreachable("100.64.1.2", 7681, "no answer in time"), vm.state.value.readProblem)
            assertEquals(1, watches.size)
            advanceTimeBy(2.seconds + 1.seconds / 1000)
            assertEquals(2, watches.size)
        }

    /** The core's `next` waits for the machine: a new size or leaving must stop it. */
    @Test
    fun `a new size watches again with it, and leaving stops watching`() =
        runTest(main.dispatcher) {
            client.waits = true
            script = { it.updates.put(screen("at ${it.fit?.cols}")) }
            val vm = viewModel(io = thread.asCoroutineDispatcher())
            val looking = look(vm)
            until { vm.state.value.text == "at null" }
            vm.fit(phone)
            advanceTimeBy(SETTLED)
            until { vm.state.value.text == "at 48" }
            assertEquals(listOf(null, phone), watches.map { it.fit })
            until { watches.first().closed }
            assertTrue(watches.first().stopped)
            assertFalse(watches.last().stopped)
            looking.cancel()
            // Watching goes on a moment, for a rotation.
            advanceTimeBy(6.seconds)
            until { watches.last().closed }
            assertTrue(watches.last().stopped)
            assertEquals(2, watches.size)
            // Given back after the watch is closed, by a call of its own on the core's thread.
            until { client.released.isNotEmpty() }
            assertEquals(listOf<Any?>("laptop", "work", 3uL, false), client.released.single())
        }

    @Test
    fun `while the conversation shows the terminal is not watched and has its own size`() =
        runTest(main.dispatcher) {
            client.waits = true
            script = { it.updates.put(screen("$ ")) }
            val vm = viewModel(thread.asCoroutineDispatcher())
            vm.fit(phone)
            look(vm)
            until { watches.size == 1 }
            vm.view.talk(true)
            until { client.released.isNotEmpty() }
            assertTrue(watches.single().closed)
            assertTrue(vm.state.value.talk)
            advanceTimeBy(20.seconds)
            runCurrent()
            assertEquals(1, watches.size)
            // Typed into the pane as before.
            vm.key(PaneKey.ENTER)
            until { client.keyed.isNotEmpty() }
            vm.view.talk(false)
            until { watches.size == 2 && !vm.state.value.talk }
        }

    @Test
    fun `a pane left in its conversation opens there again`() =
        runTest(main.dispatcher) {
            talks.choose(at, true)
            val vm = viewModel()
            assertTrue(vm.state.value.talk)
            look(vm)
            assertTrue(watches.isEmpty())
            vm.view.talk(false)
            assertFalse(talks.of(at))
        }

    /**
     * Folding the keyboard away changes the size at every frame of its
     * animation (measured: six sizes in 150 ms). Each new watch would cut the
     * one connecting: one new watch, at the size it rests at; the old screen
     * stays until then.
     */
    @Test
    fun `a keyboard folding away in steps watches again once, at the size it rests at`() =
        runTest(main.dispatcher) {
            client.waits = true
            script = { it.updates.put(screen("at ${it.fit?.rows}")) }
            val vm = viewModel(io = thread.asCoroutineDispatcher())
            look(vm)
            vm.fit(PaneFit(48u, 22u))
            until { vm.state.value.text == "at null" }
            advanceTimeBy(SETTLED)
            until { vm.state.value.text == "at 22" }
            for (rows in listOf(23, 28, 32, 38, 41, 43)) {
                vm.fit(PaneFit(48u, rows.toUShort()))
                advanceTimeBy(STEP)
                runCurrent()
            }
            assertEquals(2, watches.size)
            assertFalse(watches.last().stopped)
            assertEquals("at 22", vm.state.value.text)
            advanceTimeBy(SETTLED)
            until { vm.state.value.text == "at 43" }
            assertEquals(listOf(null, 22, 43), watches.map { it.fit?.rows?.toInt() })
            assertEquals(null, vm.state.value.readProblem)
        }

    private companion object {
        /** Longer than the view model waits for a size to rest. */
        val SETTLED = 300.milliseconds

        /** A frame of the keyboard's animation, as measured. */
        val STEP = 25.milliseconds

        const val ROUNDS = 300
        const val PAUSE_MS = 10L

        /** Long enough for an interrupted watch to give up its thread. */
        const val STOP_SECONDS = 5L
    }
}
