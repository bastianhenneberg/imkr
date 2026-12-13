@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.sessions

import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeFoldStore
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.STATE
import dev.imkr.app.core.Problem
import dev.imkr.app.markedLater
import dev.imkr.app.update.Release
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.State
import kotlin.time.Duration.Companion.seconds

class SessionsViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient()

    private val folds = FakeFoldStore()

    /** The app's version: the machine's, unless a test says otherwise. */
    private var appVersion = STATE.version

    private fun viewModel() = SessionsViewModel(client, main.dispatcher, folds, appVersion, pollEvery = 5.seconds)

    /** Looks at the screen's state, as a visible screen does, and records it. */
    private fun TestScope.look(vm: SessionsViewModel): MutableList<SessionsUiState> {
        val seen = mutableListOf<SessionsUiState>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { seen += it } }
        runCurrent()
        return seen
    }

    private val unreachable = ClientException.Unreachable("100.64.1.2", 7681u, "no answer in time")

    @Test
    fun `shows what the machine has`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            assertEquals(SessionsUiState.Shown(STATE), vm.state.value)
        }

    @Test
    fun `a machine on a newer imkr offers its release, and keeps offering it while stale`() =
        runTest(main.dispatcher) {
            appVersion = "0.21.152"
            val vm = viewModel()
            look(vm)
            assertEquals(SessionsUiState.Shown(STATE, update = Release(0, 21, 153)), vm.state.value)
            client.answer = { throw unreachable }
            vm.refresh()
            runCurrent()
            assertEquals(Release(0, 21, 153), (vm.state.value as SessionsUiState.Shown).update)
        }

    @Test
    fun `a machine on an older imkr offers nothing`() =
        runTest(main.dispatcher) {
            appVersion = "0.21.154"
            val vm = viewModel()
            look(vm)
            assertEquals(SessionsUiState.Shown(STATE), vm.state.value)
        }

    @Test
    fun `asks again every five seconds while looked at`() =
        runTest(main.dispatcher) {
            look(viewModel())
            assertEquals(1, client.calls)
            advanceTimeBy(5.seconds + 1.seconds / 1000)
            assertEquals(2, client.calls)
            advanceTimeBy(5.seconds)
            assertEquals(3, client.calls)
        }

    @Test
    fun `stops asking when nobody looks any more`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            val looking = backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect {} }
            runCurrent()
            looking.cancel()
            advanceTimeBy(6.seconds)
            val afterStop = client.calls
            advanceTimeBy(60.seconds)
            assertEquals(afterStop, client.calls)
            assertTrue(afterStop <= 2)
        }

    @Test
    fun `refresh asks at once and shows that it does`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            val seen = look(vm)
            vm.refresh()
            runCurrent()
            assertEquals(2, client.calls)
            assertTrue(SessionsUiState.Shown(STATE, refreshing = true) in seen)
            assertEquals(SessionsUiState.Shown(STATE), vm.state.value)
        }

    @Test
    fun `an unreachable machine is a state to retry from`() =
        runTest(main.dispatcher) {
            client.answer = { throw unreachable }
            val vm = viewModel()
            look(vm)
            val problem = Problem.Unreachable("100.64.1.2", 7681, "no answer in time")
            assertEquals(SessionsUiState.Failed(problem), vm.state.value)
            client.answer = { STATE }
            vm.refresh()
            runCurrent()
            assertEquals(SessionsUiState.Shown(STATE), vm.state.value)
        }

    @Test
    fun `a failed look keeps what was shown and says it is stale`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            client.answer = { throw unreachable }
            advanceTimeBy(5.seconds + 1.seconds / 1000)
            val shown = vm.state.value as SessionsUiState.Shown
            assertEquals(STATE, shown.state)
            assertTrue(shown.problem is Problem.Unreachable)
        }

    @Test
    fun `a mark for later goes to the machine, and the list is read again`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.later("laptop", "site", on = true)
            runCurrent()
            vm.later(null, "imkr", on = false)
            runCurrent()
            assertEquals(listOf(listOf<Any?>("laptop", "site", true), listOf<Any?>(null, "imkr", false)), client.marked)
            assertEquals(3, client.calls)
            assertEquals(SessionsUiState.Shown(STATE), vm.state.value)
        }

    @Test
    fun `a mark an older machine cannot keep says so apart from the list`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            client.marking = { throw ClientException.TooOld() }
            vm.later(null, "imkr", on = true)
            runCurrent()
            val shown = vm.state.value as SessionsUiState.Shown
            assertEquals(Problem.TooOld, shown.markProblem)
            // The list itself is up to date.
            assertEquals(null, shown.problem)
            client.marking = {}
            vm.later(null, "imkr", on = true)
            runCurrent()
            assertEquals(null, (vm.state.value as SessionsUiState.Shown).markProblem)
        }

    @Test
    fun `a revoked device stops asking`() =
        runTest(main.dispatcher) {
            client.answer = { throw ClientException.NotPaired() }
            val vm = viewModel()
            look(vm)
            assertEquals(SessionsUiState.Unpaired, vm.state.value)
            advanceTimeBy(60.seconds)
            assertEquals(1, client.calls)
        }

    @Test
    fun `folds come from the store and go back to it`() =
        runTest(main.dispatcher) {
            folds.stored["machine:laptop"] = false
            val vm = viewModel()
            look(vm)
            assertEquals(SessionsUiState.Shown(STATE, folds = mapOf("machine:laptop" to false)), vm.state.value)
            vm.fold("closed:codingmachine", true)
            runCurrent()
            assertEquals(
                SessionsUiState.Shown(STATE, folds = mapOf("machine:laptop" to false, "closed:codingmachine" to true)),
                vm.state.value,
            )
            assertEquals(true, folds.stored["closed:codingmachine"])
        }

    @Test
    fun `the client is closed with the screen`() {
        val store = ViewModelStore()
        ViewModelProvider.create(store, viewModelFactory { initializer { viewModel() } })[SessionsViewModel::class]
        store.clear()
        assertTrue(client.closed)
    }

    @Test
    fun `closing a session goes to the machine, and the list is read again`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            vm.close("laptop", "site")
            runCurrent()
            assertEquals(listOf(listOf<Any?>("laptop", "site", CloseTarget.Session)), client.shuts)
            assertEquals(2, client.calls)
            assertEquals(null, (vm.state.value as SessionsUiState.Shown).closeProblem)
        }

    @Test
    fun `a close the machine refused says so apart from the list`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            look(vm)
            client.shutting = { throw ClientException.TooOld() }
            vm.close(null, "imkr")
            runCurrent()
            val shown = vm.state.value as SessionsUiState.Shown
            assertEquals(Problem.TooOld, shown.closeProblem)
            assertEquals(null, shown.problem)
        }

    @Test
    fun `what another screen saw since shows at once`() =
        runTest(main.dispatcher) {
            val seen = MutableStateFlow<State?>(null)
            val vm = SessionsViewModel(client, main.dispatcher, folds, appVersion, seen, pollEvery = 5.seconds)
            look(vm)
            val started = STATE.markedLater("imkr")
            seen.value = started
            runCurrent()
            assertEquals(started, (vm.state.value as SessionsUiState.Shown).state)
            assertEquals(1, client.calls)
        }
}
