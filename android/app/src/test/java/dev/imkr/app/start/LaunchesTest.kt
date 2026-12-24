@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.start

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performSemanticsAction
import androidx.test.core.app.ApplicationProvider
import dev.imkr.app.FakeClient
import dev.imkr.app.STATE
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Problem
import dev.imkr.app.navigation.Route
import dev.imkr.app.notify.NoticeChannel
import dev.imkr.app.notify.shown
import dev.imkr.app.pane.PaneAddress
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.StartedSession
import uniffi.imkr_mobile.State

@RunWith(RobolectricTestRunner::class)
class LaunchesTest {
    @get:Rule val compose = createComposeRule()

    private val client = FakeClient()
    private val seen = MutableStateFlow<State?>(null)
    private val reported = mutableListOf<Launch>()
    private val asked = NewSession("laptop", "~/site", null, SessionStarts.AGENT, null)
    private val through = StartedSession("laptop", "site", 0u, asking = false, sent = false)

    private fun TestScope.launches(): Launches {
        val io = StandardTestDispatcher(testScheduler)
        return Launches(this, io, seen, { 0L }) { reported += it }
    }

    @Test
    fun `one left to itself stays listed and is reported once it is through`() =
        runTest {
            val launches = launches()
            val launch = launches.begin(asked, "laptop") { client }
            assertEquals("site", launch.name)
            launches.leave(launch.id)
            assertEquals(emptyList<Launch>(), reported)
            runCurrent()
            assertEquals(listOf(launch.copy(left = true, outcome = Answer.Ok(through))), reported)
            assertEquals(reported, launches.all.value)
            assertEquals(STATE, seen.value)
            assertTrue("its own connection is closed", client.closed)
            launches.drop(launch.id)
            assertEquals(emptyList<Launch>(), launches.all.value)
        }

    @Test
    fun `one still waited for is not reported`() =
        runTest {
            val launches = launches()
            launches.begin(asked, "laptop") { client }
            runCurrent()
            assertEquals(emptyList<Launch>(), reported)
            assertEquals(
                Answer.Ok(through),
                launches.all.value
                    .single()
                    .outcome,
            )
        }

    @Test
    fun `unpaired meanwhile, its machine's state is not shown and nothing is reported`() =
        runTest {
            val launches = launches()
            launches.leave(launches.begin(asked, "laptop") { client }.id)
            launches.clear()
            runCurrent()
            assertNull(seen.value)
            assertEquals(emptyList<Launch>(), reported)
            assertEquals(emptyList<Launch>(), launches.all.value)
        }

    @Test
    fun `a failed one says why and reads no state`() =
        runTest {
            client.starting = { throw ClientException.Server(409u, "there is a session site already") }
            val launches = launches()
            launches.leave(launches.begin(asked, "laptop") { client }.id)
            runCurrent()
            assertEquals(Answer.Err(Problem.Server(409, "there is a session site already")), reported.single().outcome)
            assertEquals(0, client.calls)
        }

    @Test
    fun `its notification opens the session, a failed one's nothing`() {
        val launch = Launch(1, asked, "laptop", 0)
        val at = { outcome: Answer<StartedSession>? ->
            shown(ApplicationProvider.getApplicationContext(), launch.copy(outcome = outcome))
        }
        assertNull(at(null))
        val ready = at(Answer.Ok(through))!!
        assertEquals("site is ready" to NoticeChannel.DONE, ready.title to ready.channel)
        assertEquals(Route.Pane(PaneAddress("laptop", "site", 0u), "Agent in site"), ready.open)
        val asks = at(Answer.Ok(through.copy(asking = true)))!!
        assertEquals("site asks you something first" to NoticeChannel.WAITS, asks.title to asks.channel)
        val failed = at(Answer.Err(Problem.TooOld))!!
        assertEquals("site did not start" to NoticeChannel.FAILED, failed.title to failed.channel)
        assertNull(failed.open)
    }

    @Test
    fun `the loading screen says what starts where, and lets go`() {
        var left = 0
        compose.setContent { LaunchScreen(Launch(1, asked, "laptop", 0), onLeave = { left++ }) }
        compose.onNodeWithText("Starting site").assertExists()
        compose.onNodeWithText("~/site on laptop").assertExists()
        compose.onNodeWithText("Continue in the background").performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(1, left)
    }

    @Test
    fun `its row opens the session once ready, and goes`() {
        val did = mutableListOf<String>()
        val launch = Launch(1, asked, "laptop", 0, left = true, outcome = Answer.Ok(through))
        compose.setContent { LaunchRow(launch, onOpen = { did += "open" }, onDrop = { did += "drop" }) }
        compose.onNodeWithText("site is ready").performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithContentDescription("Take site off the list").performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(listOf("open", "drop"), did)
    }
}
