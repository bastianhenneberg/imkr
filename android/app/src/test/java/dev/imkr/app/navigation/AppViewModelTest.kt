@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.navigation

import dev.imkr.app.FakeCore
import dev.imkr.app.FakeStore
import dev.imkr.app.GOOD_LINK
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.paired
import dev.imkr.app.pairedOverTls
import dev.imkr.app.pairing.Stored
import dev.imkr.app.pane.PaneAddress
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.Paired

class AppViewModelTest {
    @get:Rule val main = MainDispatcherRule()

    private val core = FakeCore()

    private fun started(store: FakeStore) = AppViewModel(store, core, main.dispatcher)

    @Test
    fun `a pairing from before TLS moves to it and is kept`() =
        runTest(main.dispatcher) {
            core.upgrading = { pairedOverTls() }
            val store = FakeStore(Stored.Found(paired()))
            val vm = started(store)
            advanceUntilIdle()
            assertEquals(listOf(paired()), core.upgraded)
            assertEquals(pairedOverTls(), vm.paired)
            assertEquals(Stored.Found(pairedOverTls()), store.stored)
            assertEquals(listOf(Route.Sessions), vm.backStack)
        }

    @Test
    fun `a pairing over TLS is not moved again`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(pairedOverTls())))
            advanceUntilIdle()
            assertEquals(emptyList<Any>(), core.upgraded)
            assertEquals(pairedOverTls(), vm.paired)
        }

    @Test
    fun `when moving fails or the machine has no TLS, the pairing stays as it was`() =
        runTest(main.dispatcher) {
            for (upgrade in listOf<() -> Nothing?>(
                { throw ClientException.Unreachable("100.64.1.2", 4658u, "nothing listens there") },
                { null },
            )) {
                core.upgrading = { upgrade() }
                val store = FakeStore(Stored.Found(paired()))
                val vm = started(store)
                advanceUntilIdle()
                assertEquals(paired(), vm.paired)
                assertEquals(Stored.Found(paired()), store.stored)
                assertEquals(listOf(Route.Sessions), vm.backStack)
            }
        }

    @Test
    fun `paired, it opens on the sessions`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            assertEquals(listOf(Route.Starting), vm.backStack)
            advanceUntilIdle()
            assertEquals(listOf(Route.Sessions), vm.backStack)
            assertEquals(paired(), vm.paired)
        }

    @Test
    fun `not paired, it opens on pairing`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore())
            advanceUntilIdle()
            assertEquals(listOf(Route.Pair()), vm.backStack)
            assertNull(vm.paired)
        }

    @Test
    fun `a pairing that cannot be read asks to pair again and is not deleted`() =
        runTest(main.dispatcher) {
            val store = FakeStore(Stored.Lost)
            val vm = started(store)
            advanceUntilIdle()
            assertEquals(listOf(Route.Pair(reason = PairAgain.Lost)), vm.backStack)
            assertEquals(0, store.cleared)
            assertEquals(Stored.Lost, store.stored)
        }

    @Test
    fun `after the pair again screen, the next start still asks for the same reason`() =
        runTest(main.dispatcher) {
            // 0.21.159 deleted here: the next start found nothing and said nothing.
            val store = FakeStore(Stored.Lost)
            started(store)
            advanceUntilIdle()
            val next = started(store)
            advanceUntilIdle()
            assertEquals(listOf(Route.Pair(reason = PairAgain.Lost)), next.backStack)
            assertEquals(0, store.cleared)
            assertEquals(Stored.Lost, store.stored)
        }

    @Test
    fun `unreadable for longer than the first reads, it is read on and the sessions come back`() =
        runTest(main.dispatcher) {
            // Measured on the phone after an update: the screen's first reads fail,
            // the live service reads it minutes later. The screen reads on too.
            val store = FakeStore(Stored.Found(pairedOverTls()), unreadable = 4 + 5)
            val vm = started(store)
            advanceTimeBy(2_000)
            assertEquals(listOf(Route.Pair(reason = PairAgain.Lost)), vm.backStack)
            advanceUntilIdle()
            assertEquals(listOf(Route.Sessions), vm.backStack)
            assertEquals(pairedOverTls(), vm.paired)
            assertEquals(0, store.cleared)
            assertEquals(4 + 5 + 1, store.reads)
        }

    @Test
    fun `reading on stops after an hour, and when the person pairs anew`() =
        runTest(main.dispatcher) {
            val lost = FakeStore(Stored.Lost)
            val vm = started(lost)
            advanceUntilIdle()
            val reads = lost.reads
            advanceTimeBy(3_600_000)
            assertEquals(reads, lost.reads)
            assertEquals(listOf(Route.Pair(reason = PairAgain.Lost)), vm.backStack)

            val store = FakeStore(Stored.Found(pairedOverTls()), unreadable = 4 + 3)
            val pairing = started(store)
            advanceTimeBy(2_000)
            pairing.onPaired(paired())
            advanceUntilIdle()
            assertEquals(paired(), pairing.paired)
            assertEquals(listOf(Route.Sessions), pairing.backStack)
        }

    @Test
    fun `a link opened behind the pair again screen is not taken away by reading on`() =
        runTest(main.dispatcher) {
            val store = FakeStore(Stored.Found(pairedOverTls()), unreadable = 4 + 3)
            val vm = started(store)
            advanceTimeBy(2_000)
            vm.openLink(GOOD_LINK)
            advanceUntilIdle()
            assertEquals(listOf(Route.Pair(link = GOOD_LINK)), vm.backStack)
        }

    @Test
    fun `after an update, a pairing unreadable for a moment stays paired`() =
        runTest(main.dispatcher) {
            // The new process: the live service has read the pairing, the
            // screen's first read finds the Keystore not answering yet.
            val store = FakeStore(Stored.Found(pairedOverTls()), unreadable = 1)
            val vm = started(store)
            advanceUntilIdle()
            assertEquals(listOf(Route.Sessions), vm.backStack)
            assertEquals(pairedOverTls(), vm.paired)
            assertEquals(0, store.cleared)
            assertEquals(Stored.Found(pairedOverTls()), store.stored)
        }

    @Test
    fun `a link opened while starting is shown once started`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            vm.openLink(GOOD_LINK)
            advanceUntilIdle()
            assertEquals(listOf(Route.Sessions, Route.Pair(link = GOOD_LINK)), vm.backStack)
        }

    @Test
    fun `a second link replaces the first, back returns to the sessions`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            advanceUntilIdle()
            vm.openLink("http://a:1/pair?code=1")
            vm.openLink(GOOD_LINK)
            assertEquals(listOf(Route.Sessions, Route.Pair(link = GOOD_LINK)), vm.backStack)
            vm.back()
            assertEquals(listOf(Route.Sessions), vm.backStack)
            vm.back()
            assertEquals(listOf(Route.Sessions), vm.backStack)
        }

    @Test
    fun `once paired, only the sessions remain`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore())
            advanceUntilIdle()
            vm.onPaired(paired("other"))
            assertEquals(listOf(Route.Sessions), vm.backStack)
            assertEquals("other", vm.paired?.machine)
        }

    @Test
    fun `forgetting drops the pairing and its key`() =
        runTest(main.dispatcher) {
            val store = FakeStore(Stored.Found(paired()))
            val vm = started(store)
            advanceUntilIdle()
            vm.forget(PairAgain.Revoked)
            advanceUntilIdle()
            assertEquals(listOf(Route.Pair(reason = PairAgain.Revoked)), vm.backStack)
            assertNull(vm.paired)
            assertEquals(Stored.Nothing, store.stored)
            assertEquals(1, store.cleared)
        }

    @Test
    fun `a pane opens over the sessions, back returns to them`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            advanceUntilIdle()
            val pane = Route.Pane(PaneAddress(null, "work", 2u), "zsh in work")
            vm.open(pane)
            assertEquals(listOf(Route.Sessions, pane), vm.backStack)
            vm.back()
            assertEquals(listOf<Route>(Route.Sessions), vm.backStack)
        }

    @Test
    fun `unpairing from anywhere leaves only pairing, without a reason`() =
        runTest(main.dispatcher) {
            val store = FakeStore(Stored.Found(paired()))
            val vm = started(store)
            advanceUntilIdle()
            vm.open(Route.Pane(PaneAddress("laptop", "notes", 4u), "codex in notes"))
            vm.forget(reason = null)
            advanceUntilIdle()
            assertEquals(listOf<Route>(Route.Pair()), vm.backStack)
            assertNull(vm.paired)
            assertEquals(1, store.cleared)
        }

    private val tapped = Route.Pane(PaneAddress(null, "php", 7u), "claude in php")

    @Test
    fun `a tapped notification opens its pane over the sessions`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            // Tapped while the app starts: shown once the pairing is read.
            vm.openTapped(tapped)
            assertEquals(listOf(Route.Starting), vm.backStack)
            advanceUntilIdle()
            assertEquals(listOf(Route.Sessions, tapped), vm.backStack)
            // Tapped again from another pane: that pane, over the sessions.
            vm.open(Route.Pane(PaneAddress("laptop", "notes", 4u), "codex in notes"))
            vm.openTapped(tapped)
            assertEquals(listOf(Route.Sessions, tapped), vm.backStack)
            vm.back()
            assertEquals(listOf<Route>(Route.Sessions), vm.backStack)
        }

    @Test
    fun `another pane of the session takes the place of the one on screen`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            advanceUntilIdle()
            vm.open(tapped)
            val next = Route.Pane(PaneAddress(null, "php", 8u), "zsh in php")
            vm.switchTo(next)
            vm.switchTo(tapped)
            vm.switchTo(next)
            // However many panes were looked at, back leads to the sessions.
            assertEquals(listOf(Route.Sessions, next), vm.backStack)
            vm.back()
            assertEquals(listOf<Route>(Route.Sessions), vm.backStack)
        }

    @Test
    fun `a started session's pane takes the form's place, back leads to the sessions`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            advanceUntilIdle()
            vm.open(Route.NewSession)
            val started = Route.Pane(PaneAddress("laptop", "site", 0u), "Agent in site")
            vm.switchTo(started)
            assertEquals(listOf(Route.Sessions, started), vm.backStack)
        }

    @Test
    fun `the window's layout starts folded and stays as left from pane to pane`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            advanceUntilIdle()
            assertEquals(false, vm.paneLayout)
            vm.open(tapped)
            vm.paneLayout = true
            vm.switchTo(Route.Pane(PaneAddress(null, "php", 8u), "zsh in php"))
            assertEquals(true, vm.paneLayout)
        }

    @Test
    fun `a tapped question opens its board over the sessions`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore(Stored.Found(paired())))
            val question = Route.Questions("laptop", "keeper", 7u)
            vm.openTapped(question)
            advanceUntilIdle()
            assertEquals(listOf(Route.Sessions, question), vm.backStack)
        }

    @Test
    fun `a tapped notification without a pairing opens nothing`() =
        runTest(main.dispatcher) {
            val vm = started(FakeStore())
            vm.openTapped(tapped)
            advanceUntilIdle()
            assertEquals(listOf(Route.Pair()), vm.backStack)
        }

    @Test
    fun `unpairing stops the notifications of that pairing`() =
        runTest(main.dispatcher) {
            val stopped = mutableListOf<Paired>()
            val store = FakeStore(Stored.Found(paired()))
            val vm = AppViewModel(store, core, main.dispatcher, onForget = { stopped += it })
            advanceUntilIdle()
            vm.forget(reason = null)
            assertEquals(listOf(paired()), stopped)
            // Already unpaired: nothing more to stop.
            vm.forget(reason = null)
            assertEquals(listOf(paired()), stopped)
        }
}
