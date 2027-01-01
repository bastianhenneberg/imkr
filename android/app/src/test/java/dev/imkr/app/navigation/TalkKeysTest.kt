package dev.imkr.app.navigation

import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import dev.imkr.app.AppGraph
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeCore
import dev.imkr.app.FakeFoldStore
import dev.imkr.app.FakeStore
import dev.imkr.app.FakeTalkFeed
import dev.imkr.app.pairedOverTls
import dev.imkr.app.pairing.Stored
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.talk.permission
import dev.imkr.app.talk.prompt
import dev.imkr.app.talk.talk
import kotlinx.coroutines.asCoroutineDispatcher
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkUpdate
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors

/** The whole app at a pane that shows its conversation: when its keys go to the pane, and as what. */
@RunWith(RobolectricTestRunner::class)
class TalkKeysTest {
    @get:Rule val compose = createComposeRule()

    private val feeds = CopyOnWriteArrayList<FakeTalkFeed>()
    private val client = FakeClient().also { it.talking = { feed -> feeds += feed } }

    /** Where the core's calls wait, as on Dispatchers.IO. */
    private val threads = Executors.newCachedThreadPool()

    @After
    fun stopThreads() {
        threads.shutdownNow()
    }

    private fun says(talk: Talk) = feeds.last().updates.put { TalkUpdate.Now(talk) }

    private fun enter() = compose.onNodeWithContentDescription("Enter")

    /** The calls come back from other threads, and the screen moves on only when told to. */
    private fun within(
        what: String,
        found: () -> Boolean,
    ) {
        val deadline = System.nanoTime() + WITHIN_NS
        while (!found()) {
            assertTrue(what, System.nanoTime() < deadline)
            Thread.sleep(20)
            compose.waitForIdle()
        }
    }

    private fun enterIs(assert: () -> Unit) = within("Enter as expected") { runCatching(assert).isSuccess }

    @Test
    fun `keys go from a conversation only while nothing waits, and say where they come from`() {
        val at = PaneAddress(null, "imkr", 0u)
        val graph =
            AppGraph(
                ApplicationProvider.getApplicationContext(),
                core = FakeCore().also { it.client = client },
                io = threads.asCoroutineDispatcher(),
                folds = FakeFoldStore(),
                appVersion = "0.21.176",
            )
        graph.talks.choose(at, true)
        val navigation = AppViewModel(FakeStore(Stored.Found(pairedOverTls())), graph.core, graph.io)
        compose.setContent { ImkrNavDisplay(graph, navigation) }
        within("the sessions are there") { client.calls > 0 }
        navigation.open(Route.Pane(at, "claude"))
        within("the conversation is watched") { feeds.isNotEmpty() }
        enter().assertIsNotEnabled()

        says(talk(prompt(1, "go")))
        enterIs { enter().assertIsEnabled() }
        says(talk(prompt(1, "go"), number = 2, asks = permission("rm -r build")))
        enterIs { enter().assertIsNotEnabled() }
        says(talk(prompt(1, "go"), number = 3))
        enterIs { enter().assertIsEnabled() }

        enter().performClick()
        within("the key is typed") { client.saidNoDialog.isNotEmpty() }
        assertEquals(listOf(PaneKey.ENTER), client.keyed.single().last())
        assertEquals(listOf(true), client.saidNoDialog)
    }

    private companion object {
        const val WITHIN_NS = 10_000_000_000L
    }
}
