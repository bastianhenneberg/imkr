@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.start

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.lifecycle.ViewModelStore
import dev.imkr.app.FakeClient
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.STATE
import dev.imkr.app.core.Problem
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.StartedSession
import uniffi.imkr_mobile.State

class NewSessionViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient()
    private val seen = MutableStateFlow<State?>(STATE)

    private val reported = mutableListOf<Launch>()
    private val launches = Launches(CoroutineScope(main.dispatcher), main.dispatcher, seen, { 0L }) { reported += it }

    private fun viewModel() = NewSessionViewModel(client, main.dispatcher, seen, launches) { client }

    @Test
    fun `the machines that answer, the paired one chosen, its home's folders listed`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            runCurrent()
            val state = vm.state.value
            // desktop is off; kiserver answered with no sessions.
            assertEquals(
                listOf(Place(null, "codingmachine"), Place("laptop", "laptop"), Place("kiserver", "kiserver")),
                state.machines,
            )
            assertNull(state.host)
            assertEquals(HOME, state.dir)
            assertEquals(listOf("api", "site"), state.folders)
            assertEquals(listOf<Pair<String?, String>>(null to "~"), client.listed)
            // Known from the list's last look: not asked again.
            assertEquals(0, client.calls)
        }

    @Test
    fun `folders are walked into, up past the home to the top, and home again`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            runCurrent()
            vm.into("api")
            runCurrent()
            assertEquals("~/api", vm.state.value.dir)
            assertEquals("api", vm.state.value.folderName)
            vm.into("src")
            vm.up()
            runCurrent()
            assertEquals("~/api", vm.state.value.dir)
            vm.up()
            assertEquals(HOME, vm.state.value.dir)
            vm.up()
            assertEquals("/", vm.state.value.dir)
            assertFalse(vm.state.value.canGoUp)
            vm.into("srv")
            assertEquals("/srv", vm.state.value.dir)
            vm.into("www")
            vm.up()
            assertEquals("/srv", vm.state.value.dir)
            vm.home()
            runCurrent()
            assertEquals(HOME, vm.state.value.dir)
            assertEquals(null to "~", client.listed.last())
        }

    @Test
    fun `another machine starts from its home again, its folders read there`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            runCurrent()
            vm.into("api")
            vm.choose("laptop")
            runCurrent()
            assertEquals("laptop", vm.state.value.host)
            assertEquals(HOME, vm.state.value.dir)
            assertEquals(Pair<String?, String>("laptop", "~"), client.listed.last())
        }

    @Test
    fun `an agent session starts with its name and first message, and the lists are told at once`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            runCurrent()
            vm.choose("laptop")
            vm.into("site")
            vm.name.setTextAndPlaceCursorAtEnd("  ")
            vm.message.setTextAndPlaceCursorAtEnd("look at the failing test")
            vm.start()
            assertTrue(vm.state.value.starting)
            assertEquals(
                "laptop" to "site",
                vm.state.value.launch
                    ?.let { it.machine to it.name },
            )
            runCurrent()
            assertEquals(
                listOf(NewSession("laptop", "~/site", null, SessionStarts.AGENT, "look at the failing test")),
                client.starts,
            )
            assertEquals(StartedSession("laptop", "site", 0u, asking = false, sent = true), vm.state.value.started)
            // Seen through here: nothing left for the list.
            assertEquals(emptyList<Launch>(), launches.all.value)
            // Asked again, for the session list and the tabs.
            assertEquals(1, client.calls)
        }

    @Test
    fun `a shell gets no message, even one typed before`() =
        runTest(main.dispatcher) {
            val vm = viewModel()
            runCurrent()
            vm.message.setTextAndPlaceCursorAtEnd("rm -rf build")
            vm.name.setTextAndPlaceCursorAtEnd("scratch")
            vm.starts(SessionStarts.SHELL)
            vm.start()
            runCurrent()
            assertEquals(listOf(NewSession(null, "~", "scratch", SessionStarts.SHELL, null)), client.starts)
        }

    @Test
    fun `a refused start says why and keeps the form`() =
        runTest(main.dispatcher) {
            client.starting = { throw ClientException.Server(409u, "there is a session site already") }
            val vm = viewModel()
            runCurrent()
            vm.start()
            runCurrent()
            assertEquals(Problem.Server(409, "there is a session site already"), vm.state.value.problem)
            assertNull(vm.state.value.started)
            // Seen through here: nothing left for the list.
            assertEquals(emptyList<Launch>(), launches.all.value)
        }

    @Test
    fun `a machine too old for it says so where the folders would be`() =
        runTest(main.dispatcher) {
            client.folders = { throw ClientException.TooOld() }
            val vm = viewModel()
            runCurrent()
            assertEquals(Problem.TooOld, vm.state.value.foldersProblem)
            assertEquals(emptyList<String>(), vm.state.value.folders)
        }

    @Test
    fun `left while it starts, it goes on and the list has it`() =
        runTest(main.dispatcher) {
            val store = ViewModelStore()
            val vm = viewModel().also { store.put("form", it) }
            runCurrent()
            vm.into("site")
            vm.start()
            store.clear()
            assertTrue(
                launches.all.value
                    .single()
                    .left,
            )
            runCurrent()
            assertEquals(1, client.starts.size)
            assertEquals(listOf("site"), reported.map { it.name })
            assertEquals(reported, launches.all.value)
        }
}
