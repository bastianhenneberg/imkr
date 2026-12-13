@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.navigation

import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.test.core.app.ApplicationProvider
import dev.imkr.app.AppGraph
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeCore
import dev.imkr.app.FakeFoldStore
import dev.imkr.app.FakeStore
import dev.imkr.app.GOOD_LINK
import dev.imkr.app.STATE
import dev.imkr.app.paired
import dev.imkr.app.pairedOverTls
import dev.imkr.app.pairing.Stored
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.session
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.Paired
import uniffi.imkr_mobile.State
import kotlin.coroutines.CoroutineContext

/**
 * Pairing again while the app runs: every screen that holds a connection
 * works with the new pairing at once, and the old connections are closed.
 */
@RunWith(RobolectricTestRunner::class)
class RepairTest {
    @get:Rule val compose = createComposeRule()

    private val core = FakeCore()

    /** Each connection's own client, in the order they were made. */
    private val clients = mutableListOf<Pair<Paired, FakeClient>>()

    /** Machine B: another machine, over TLS, whose list has a session of its own. */
    private val machineB = pairedOverTls().copy(machine = "machine-b", host = "100.64.9.9")

    init {
        core.connecting = { paired ->
            FakeClient().also { client ->
                if (paired == machineB) client.answer = { stateWith("only-on-b") }
                clients += paired to client
            }
        }
    }

    private fun stateWith(name: String): State {
        val machine = STATE.machines[0].copy(sessions = listOf(session(name)))
        return STATE.copy(machines = listOf(machine))
    }

    private fun shown(
        stored: Stored,
        io: CoroutineDispatcher = UnconfinedTestDispatcher(),
    ): AppViewModel {
        val graph =
            AppGraph(
                ApplicationProvider.getApplicationContext(),
                core = core,
                io = UnconfinedTestDispatcher(),
                folds = FakeFoldStore(),
                appVersion = "0.21.176",
            )
        val navigation = AppViewModel(FakeStore(stored), core, io)
        compose.setContent { ImkrNavDisplay(graph, navigation) }
        compose.waitForIdle()
        return navigation
    }

    @Test
    fun `paired again by link, the list shows the new machine at once and the old connection is closed`() {
        val navigation = shown(Stored.Found(pairedOverTls()))
        compose.onNodeWithText("imkr").assertExists()

        navigation.openLink(GOOD_LINK)
        compose.waitForIdle()
        navigation.onPaired(machineB)
        compose.waitForIdle()

        compose.onNodeWithText("only-on-b").assertExists()
        compose.onNodeWithText("imkr").assertDoesNotExist()
        val (old, new) = clients.partition { it.first != machineB }
        assertTrue("no connection to the old machine is left open", old.all { it.second.closed })
        assertEquals(1, new.size)
        assertTrue(new.single().second.calls > 0)
    }

    @Test
    fun `paired again from a pane and a question board, none of their connections stays open`() {
        val navigation = shown(Stored.Found(pairedOverTls()))
        navigation.open(Route.Questions(null, "imkr"))
        compose.waitForIdle()
        navigation.open(Route.Pane(PaneAddress(null, "imkr", 0u), "shell"))
        compose.waitForIdle()
        val beforeRepair = clients.toList()
        assertTrue("the screens connected", beforeRepair.size >= 4)

        navigation.openLink(GOOD_LINK)
        compose.waitForIdle()
        navigation.onPaired(machineB)
        compose.waitForIdle()

        val open = beforeRepair.withIndex().filter { !it.value.second.closed }.map { it.index }
        assertEquals("connections still open, by the order they were made", emptyList<Int>(), open)
        compose.onNodeWithText("only-on-b").assertExists()
    }

    @Test
    fun `a pairing moved to TLS at start is what the list works with from then on`() {
        core.upgrading = { machineB }
        // The move takes its time: the list is up, on the pairing from before, when it is done.
        val io = OneByOne()
        shown(Stored.Found(paired()), io)
        io.next() // the stored pairing read
        compose.waitForIdle()
        compose.onNodeWithText("imkr").assertExists()
        io.next() // the move
        compose.waitForIdle()

        compose.onNodeWithText("only-on-b").assertExists()
        clients.filter { it.first != machineB }.forEach { (_, client) -> assertTrue(client.closed) }
    }
}

/** Runs what is dispatched to it one task at a time, when told to. */
private class OneByOne : CoroutineDispatcher() {
    private val waiting = ArrayDeque<Runnable>()

    override fun dispatch(
        context: CoroutineContext,
        block: Runnable,
    ) {
        waiting += block
    }

    fun next() = waiting.removeFirst().run()
}
