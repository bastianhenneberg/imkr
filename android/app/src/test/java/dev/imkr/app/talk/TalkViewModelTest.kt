@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.talk

import dev.imkr.app.BlockingCalls
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeTalkFeed
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.until
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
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
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkUpdate
import uniffi.imkr_mobile.TalkWhole
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.time.Duration.Companion.seconds

/** A conversation followed while somebody looks. */
class TalkViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient()

    /** Where the core's blocking calls wait, as on Dispatchers.IO; two: older rows come while `next` waits. */
    private val threads = Executors.newFixedThreadPool(2)

    private val io = BlockingCalls(threads.asCoroutineDispatcher())

    private val viewModel by lazy {
        TalkViewModel(client, io, PaneAddress("laptop", "work", 3u))
    }

    private val shown get() = viewModel.state.value
    private val ids get() = shown.talk?.rows?.map { it.id }

    @After
    fun stopThreads() {
        threads.shutdownNow()
        assertTrue("a call did not stop", threads.awaitTermination(5, TimeUnit.SECONDS))
    }

    private fun TestScope.look(): Job {
        val now = UnconfinedTestDispatcher(testScheduler)
        return backgroundScope.launch(now) { viewModel.state.collect { } }
    }

    private fun now(talk: Talk): () -> TalkUpdate? = { TalkUpdate.Now(talk) }

    private val gone: () -> TalkUpdate? = { throw ClientException.Unreachable("laptop", 4657u, "no route") }

    @Test
    fun `what is said shows as it comes`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(now(talk(prompt(1, "go")))) }
            val looking = look()
            until("the first row") { ids == listOf("e1") }
            val first = shown.talk?.rows?.first()
            client.talkFeeds
                .single()
                .updates
                .put(now(talk(prompt(1, "go"), said(2, "Done."), number = 2)))
            until("the answer") { ids == listOf("e1", "e2") }
            // Not drawn again when it did not change.
            assertSame(first, shown.talk?.rows?.first())
            looking.cancel()
            advanceTimeBy(6.seconds)
            until("nobody looks, nothing is followed") { client.talkFeeds.single().closed }
        }

    @Test
    fun `a lost connection says so, keeps what was read and goes on`() =
        runTest(main.dispatcher) {
            client.talking = { feed ->
                if (client.talkFeeds.size == 1) {
                    feed.updates.put(now(talk(prompt(1, "go"))))
                    feed.updates.put(gone)
                }
            }
            val looking = look()
            until("the loss") { shown.problem is Problem.Unreachable }
            assertEquals(listOf("e1"), ids)
            until("the lost one is put away") { client.talkFeeds.single().closed && io.idle }
            runCurrent()
            advanceTimeBy(3.seconds)
            until("another connection") { client.talkFeeds.size == 2 }
            client.talkFeeds
                .last()
                .updates
                .put(now(talk(prompt(1, "go"), said(2, "Done."), number = 2)))
            until("it goes on") { ids == listOf("e1", "e2") }
            assertEquals(null, shown.problem)
            looking.cancel()
            advanceTimeBy(6.seconds)
            until("closed") { client.talkFeeds.all { it.closed } }
        }

    @Test
    fun `a machine too old is asked once`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(FakeTalkFeed.TOO_OLD) }
            look()
            until("too old") { shown.tooOld }
            advanceTimeBy(20.seconds)
            runCurrent()
            assertEquals(1, client.talkFeeds.size)
            assertEquals(null, shown.problem)
        }

    @Test
    fun `a machine updated meanwhile is asked again at the next look`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(FakeTalkFeed.TOO_OLD) }
            val looking = look()
            until("too old") { shown.tooOld }
            looking.cancel()
            advanceTimeBy(6.seconds)
            runCurrent()
            client.talking = { it.updates.put(now(talk(prompt(1, "go")))) }
            look()
            until("it tells") { ids == listOf("e1") }
            assertFalse(shown.tooOld)
            assertEquals(2, client.talkFeeds.size)
        }

    /** The dialog is not seen from here, and Enter would say yes to it. */
    @Test
    fun `keys go to the pane only while it is known that no dialog waits`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(now(talk(prompt(1, "go")))) }
            assertFalse("nothing is known yet", shown.typing)
            look()
            until("no dialog") { shown.typing }
            val feed = client.talkFeeds.single()
            feed.updates.put(now(talk(prompt(1, "go"), number = 2, asks = permission("rm -r build"))))
            until("a dialog") { !shown.typing }
            feed.updates.put(now(talk(prompt(1, "go"), number = 3)))
            until("answered") { shown.typing }
            feed.updates.put(now(talk(prompt(1, "go"), number = 4, state = AgentState.BLOCKED)))
            until("one that is not told") { !shown.typing }
            feed.updates.put(now(talk(prompt(1, "go"), number = 5)))
            until("answered too") { shown.typing }
            feed.updates.put(gone)
            until("the connection is lost") { shown.problem != null }
            assertFalse(shown.typing)
        }

    @Test
    fun `another look does not take what was read before for what is so now`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(now(talk(prompt(1, "go")))) }
            val looking = look()
            until("no dialog") { shown.typing }
            looking.cancel()
            advanceTimeBy(6.seconds)
            runCurrent()
            client.talking = { }
            look()
            until("another look") { client.talkFeeds.size == 2 }
            assertFalse(shown.typing)
            assertEquals(listOf("e1"), ids)
        }

    @Test
    fun `a phone the machine does not know any more is told apart`() =
        runTest(main.dispatcher) {
            client.talking = { feed -> feed.updates.put { throw ClientException.NotPaired() } }
            look()
            until("unpaired") { shown.unpaired }
        }

    @Test
    fun `what was said before comes when asked for`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(now(talk(said(5, "Done."), number = 3, older = true))) }
            look()
            until("the first page") { ids == listOf("e5") }
            client.olderTalk = { throw ClientException.Unreachable("laptop", 4657u, "no route") }
            viewModel.older()
            until("it failed") { shown.olderProblem != null }
            assertFalse(shown.loadingOlder)
            client.olderTalk = { talk(prompt(4, "go"), said(5, "Done."), number = 4) }
            viewModel.older()
            until("the older page") { ids == listOf("e4", "e5") }
            assertEquals(null, shown.olderProblem)
            // What set out before that and came after it is old.
            client.talkFeeds
                .single()
                .updates
                .put(now(talk(said(5, "Done."), number = 3)))
            client.talkFeeds
                .single()
                .updates
                .put { TalkUpdate.Problem("no such pane") }
            until("the problem after it") { shown.problem != null }
            assertEquals(listOf("e4", "e5"), ids)
        }

    @Test
    fun `a step opens with all of it, and why it does not`() =
        runTest(main.dispatcher) {
            client.talking = { it.updates.put(now(talk(prompt(1, "go")))) }
            look()
            until("the first row") { ids != null }
            viewModel.open(7u)
            until("all of it") { shown.opened?.whole is TalkWhole.Row }
            assertEquals(listOf<ULong>(7u), client.opened)
            client.entry = { throw ClientException.Server(409u, "gone") }
            viewModel.open(8u)
            until("why not") { shown.opened?.problem != null }
            assertEquals(null, shown.opened?.whole)
            viewModel.shut()
            until("put away") { shown.opened == null }
        }
}
