@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.SPLIT
import dev.imkr.app.STATE
import dev.imkr.app.WAITING_STATE
import dev.imkr.app.core.Problem
import dev.imkr.app.pane
import dev.imkr.app.session
import dev.imkr.app.until
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.PaneSplit
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.State
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.time.Duration.Companion.seconds

class WindowsViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    /** Where the core's blocking calls run when the state is watched, as on io. */
    private val threads = Executors.newFixedThreadPool(4)
    private val io = threads.asCoroutineDispatcher()

    /**
     * A watch still waiting on [threads] resumes the view model's coroutine on
     * Dispatchers.Main when it is interrupted: waiting for that while [main]
     * is still set keeps it out of the next test.
     */
    @After
    fun stopThreads() {
        threads.shutdownNow()
        assertTrue("the watch threads did not stop", threads.awaitTermination(5, TimeUnit.SECONDS))
    }

    private val client = FakeClient()
    private val seen = MutableStateFlow<State?>(null)

    private fun viewModel(
        host: String?,
        name: String,
    ) = WindowsViewModel(client, main.dispatcher, host, name, seen, pollEvery = 5.seconds)

    private fun TestScope.look(vm: WindowsViewModel) {
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.session.collect { } }
        runCurrent()
    }

    /** [STATE] with [SPLIT] on the paired machine. */
    private val withSplit =
        STATE.copy(
            machines = STATE.machines.mapIndexed { i, m -> if (i == 0) m.copy(sessions = m.sessions + SPLIT) else m },
        )

    @Test
    fun `the session list's last look shows the windows at once, before the machine answers`() =
        runTest(main.dispatcher) {
            seen.value = withSplit
            client.answer = { throw ClientException.Unreachable("100.64.1.2", 7681u, "no answer in time") }
            val vm = viewModel(null, "android-fenster")
            assertEquals(SPLIT, vm.session.value)
            look(vm)
            // A failed look keeps what was known.
            assertEquals(SPLIT, vm.session.value)
        }

    @Test
    fun `it asks again while looked at, and keeps the answer for the others`() =
        runTest(main.dispatcher) {
            val vm = viewModel(null, "android-fenster")
            look(vm)
            assertNull(vm.session.value)
            assertEquals(STATE, seen.value)
            client.answer = { withSplit }
            advanceTimeBy(5.seconds)
            runCurrent()
            assertEquals(SPLIT, vm.session.value)
            assertEquals(withSplit, seen.value)
            assertEquals(2, client.calls)
        }

    @Test
    fun `a session of the same name on another machine is another session`() =
        runTest(main.dispatcher) {
            seen.value = STATE
            val laptop: Session? = viewModel("laptop", "site").session.value
            assertEquals("site", laptop?.name)
            assertEquals("laptop", laptop?.host)
            assertNull(viewModel(null, "site").session.value)
        }

    @Test
    fun `a split goes to the machine, the new pane comes back to show, the tabs are read at once`() =
        runTest(main.dispatcher) {
            client.answer = { withSplit }
            val vm = viewModel(null, "android-fenster")
            look(vm)
            val before = client.calls
            vm.split(1u, PaneSplit.BELOW)
            runCurrent()
            assertEquals(listOf(listOf<Any?>(null, "android-fenster", 1uL, PaneSplit.BELOW)), client.splits)
            assertEquals(Changes(done = Changed.Split(9u)), vm.change.value)
            assertEquals(before + 1, client.calls)
            vm.followed()
            assertEquals(Changes(), vm.change.value)
        }

    @Test
    fun `closing names the pane to show next, of the window, of another window, or none`() =
        runTest(main.dispatcher) {
            client.answer = { withSplit }
            val vm = viewModel(null, "android-fenster")
            look(vm)
            val next = { what: CloseTarget, shown: Int ->
                vm.shut(what, shown.toULong())
                runCurrent()
                val done = vm.change.value.done as Changed.Shut
                vm.followed()
                done.next?.id?.toInt()
            }
            assertEquals(0, next(CloseTarget.Pane(1u), 1))
            assertEquals(3, next(CloseTarget.Window(1u), 1))
            assertEquals(null, next(CloseTarget.Session, 1))
            assertEquals(CloseTarget.Session, client.shuts.last()[2])
        }

    @Test
    fun `a refused change says why, and only one is asked at a time`() =
        runTest(main.dispatcher) {
            val vm = viewModel(null, "android-fenster")
            look(vm)
            client.splitting = { throw ClientException.TooOld() }
            vm.split(1u, PaneSplit.WINDOW)
            vm.split(1u, PaneSplit.WINDOW)
            runCurrent()
            assertEquals(1, client.splits.size)
            assertEquals(Changes(problem = Problem.TooOld), vm.change.value)
        }

    @Test
    fun `a closed pane leaves its window's other pane on screen, not the first window's`() =
        runTest(main.dispatcher) {
            val two = session("zwei", pane(0, "claude", 1, "a"), pane(1, "zsh", 2, "b"), pane(2, "cargo", 2, "b"))
            client.answer = { STATE.copy(machines = listOf(STATE.machines[0].copy(sessions = listOf(two)))) }
            val vm = viewModel(null, "zwei")
            look(vm)
            vm.shut(CloseTarget.Pane(2u), 2u)
            runCurrent()
            assertEquals(1uL, (vm.change.value.done as Changed.Shut).next?.id)
        }

    @Test
    fun `a machine that watches live is asked nothing while the pane is open, and a change shows at once`() =
        runTest(main.dispatcher) {
            client.watchingState = { feed -> feed.states.put { STATE } }
            val vm = WindowsViewModel(client, io, null, "android-fenster", seen, pollEvery = 5.seconds)
            look(vm)
            until("the state kept") { seen.value == STATE }
            advanceTimeBy(60.seconds)
            runCurrent()
            assertEquals(0, client.calls)
            assertEquals(1, client.stateFeeds.size)
            client.stateFeeds
                .single()
                .states
                .put { withSplit }
            until("the split shown") { vm.session.value == SPLIT }
            assertEquals(withSplit, seen.value)
            assertEquals(0, client.calls)
        }

    @Test
    fun `the other sessions that wait come with the live watch, the next first, without asking`() =
        runTest(main.dispatcher) {
            client.watchingState = { feed -> feed.states.put { STATE } }
            val vm = WindowsViewModel(client, io, null, "android4-design", seen, pollEvery = 5.seconds)
            backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.waiting.collect { } }
            look(vm)
            // In STATE only the keeper imkr waits besides the session shown.
            until("the keeper counted") { vm.waiting.value.map { it.name } == listOf("imkr") }
            client.stateFeeds
                .single()
                .states
                .put { WAITING_STATE }
            until("laptop's review counted, next") { vm.waiting.value.map { it.name } == listOf("review", "imkr") }
            assertEquals(0, client.calls)
            assertEquals(1, client.stateFeeds.size)
        }

    @Test
    fun `the waiting sessions are known at once from the list's last look`() =
        runTest(main.dispatcher) {
            seen.value = WAITING_STATE
            client.answer = { throw ClientException.Unreachable("100.64.1.2", 7681u, "no answer in time") }
            val vm = viewModel("laptop", "review")
            assertEquals(listOf("imkr", "android4-design"), vm.waiting.value.map { it.name })
        }
}
