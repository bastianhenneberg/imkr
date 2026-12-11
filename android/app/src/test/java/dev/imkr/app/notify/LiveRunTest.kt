package dev.imkr.app.notify

import dev.imkr.app.FakeCore
import dev.imkr.app.FakeLive
import dev.imkr.app.FakeNoticeStore
import dev.imkr.app.FakeStore
import dev.imkr.app.pairedOverTls
import dev.imkr.app.pairing.Stored
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.imkr_mobile.LiveEvent
import uniffi.imkr_mobile.LiveException

class LiveRunTest {
    private val core = FakeCore()
    private val store = FakeStore(Stored.Found(pairedOverTls()))
    private val statuses = mutableListOf<LiveStatus>()

    private fun liveRun() = LiveRun(store, FakeNoticeStore(), core, {}) { _, now -> statuses += now }

    @Test
    fun `ended by the machine, the service's end afterwards does not touch the closed connection`() {
        // Bug 1769: another certificate ends it for good; the service stops itself, and its
        // onDestroy ends the run, after the connection was closed.
        core.live = FakeLive(LiveEvent.Connected(1u), end = LiveException.WrongCertificate("100.64.1.2"))
        val run = liveRun()
        val ended = run.run()
        assertEquals(pairedOverTls().machine, (ended as LiveEnd.Ended).machine)
        assertTrue(ended.why is LiveException.WrongCertificate)
        assertTrue(core.live.closed)
        run.end()
        run.retryNow()
        assertEquals(false, core.live.stopped)
        assertEquals(listOf<LiveStatus>(LiveStatus.Connected), statuses)
    }

    @Test
    fun `ended before it listens, it leaves nothing open and says nothing`() {
        val run = liveRun()
        run.end()
        assertEquals(LiveEnd.Nothing, run.run())
        assertTrue(core.listened.isEmpty() || core.live.closed)
        assertEquals(emptyList<LiveStatus>(), statuses)
    }

    @Test
    fun `without a pairing there is nothing to listen to`() {
        store.stored = Stored.Nothing
        assertEquals(LiveEnd.Nothing, liveRun().run())
        assertEquals(emptyList<Any>(), core.listened)
    }
}
