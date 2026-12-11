@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.SPLIT
import dev.imkr.app.STATE
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.State
import kotlin.time.Duration.Companion.seconds

class WindowsViewModelTest {
    @get:Rule val main = MainDispatcherRule()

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
}
