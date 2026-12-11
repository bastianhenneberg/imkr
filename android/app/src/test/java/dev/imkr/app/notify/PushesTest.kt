@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.notify

import dev.imkr.app.FakeCore
import dev.imkr.app.FakeNoticeStore
import dev.imkr.app.FakeStore
import dev.imkr.app.NOTICE
import dev.imkr.app.STATE
import dev.imkr.app.paired
import dev.imkr.app.pairing.Stored
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.imkr_mobile.Notice
import uniffi.imkr_mobile.NoticeKind
import uniffi.imkr_mobile.PushTarget

class PushesTest {
    private val dispatcher = StandardTestDispatcher()
    private val core = FakeCore()
    private val pairing = FakeStore(Stored.Found(paired()))
    private val store = FakeNoticeStore()
    private val shown = mutableListOf<Notice>()

    private val target = PushTarget("https://ntfy.example/upX?up=1", "BKey", "Auth")

    private fun TestScope.pushes() = Pushes(core, pairing, store, { shown += it }, this, dispatcher)

    @Test
    fun `an endpoint and its keys are kept and told to the paired machine with the chosen kinds`() =
        runTest(dispatcher) {
            pushes().endpoint(target)
            advanceUntilIdle()
            assertEquals(target, store.target)
            assertEquals(listOf(paired()), core.connected)
            assertEquals(listOf(target to DEFAULT_KINDS.toList()), core.client.pushes)
            assertTrue("the client is closed after the call", core.client.closed)
        }

    @Test
    fun `not paired, the endpoint is kept and nobody is told`() =
        runTest(dispatcher) {
            pairing.stored = Stored.Nothing
            pushes().endpoint(target)
            advanceUntilIdle()
            assertEquals(target, store.target)
            assertEquals(emptyList<Any>(), core.client.pushes)
        }

    @Test
    fun `other kinds chosen are told with the endpoint the machine has`() =
        runTest(dispatcher) {
            val pushes = pushes()
            pushes.kindsChanged()
            advanceUntilIdle()
            // No endpoint yet: nothing to tell.
            assertEquals(emptyList<Any>(), core.client.pushes)
            store.target = target
            store.choice = NoticeChoice(on = true, kinds = setOf(NoticeKind.DONE))
            pushes.kindsChanged()
            advanceUntilIdle()
            assertEquals(listOf(target to listOf(NoticeKind.DONE)), core.client.pushes)
        }

    @Test
    fun `gone or unpaired, the machine is told to stop`() =
        runTest(dispatcher) {
            store.target = target
            val pushes = pushes()
            pushes.gone()
            advanceUntilIdle()
            assertNull(store.target)
            assertEquals(listOf(null to DEFAULT_KINDS.toList()), core.client.pushes)
            // Unpairing clears the store at the same time: the pairing in hand is told.
            pairing.stored = Stored.Nothing
            pushes.unpaired(paired("other"))
            advanceUntilIdle()
            assertEquals(paired("other"), core.connected.last())
            assertEquals(2, core.client.pushes.size)
        }

    @Test
    fun `a message from the machine is shown, anything else is dropped`() =
        runTest(dispatcher) {
            val pushes = pushes()
            pushes.message("blocked".encodeToByteArray(), decrypted = true)
            pushes.message("someone who knows the endpoint".encodeToByteArray(), decrypted = true)
            // Readable, but not encrypted for this phone: not from the machine.
            pushes.message("blocked".encodeToByteArray(), decrypted = false)
            assertEquals(listOf(NOTICE), shown)
        }

    @Test
    fun `an open app tells what changed between its looks, unless pushes do`() {
        val local = LocalNotices(core, store) { shown += it }
        core.changes = listOf(NOTICE)
        // The first look has nothing to compare with.
        local.seen(STATE)
        assertEquals(emptyList<Notice>(), shown)
        local.seen(STATE)
        assertEquals(listOf(STATE.machines to STATE.machines), core.compared)
        assertEquals(listOf(NOTICE), shown)
        // With an endpoint the pushes tell it: not twice.
        store.target = target
        local.seen(STATE)
        assertEquals(listOf(NOTICE), shown)
    }
}
