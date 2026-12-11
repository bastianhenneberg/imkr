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
    private var unreadable = 0
    private val waits = mutableListOf<Long>()

    private fun liveRun(pause: ((Long) -> Unit)? = { waits += it }) =
        LiveRun(
            store,
            FakeNoticeStore(),
            core,
            {},
            object : LiveReport {
                override fun status(
                    machine: String,
                    now: LiveStatus,
                ) {
                    statuses += now
                }

                override fun unreadable() {
                    unreadable++
                }
            },
            pause = pause,
        )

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

    @Test
    fun `after an update, a pairing unreadable for a moment is read again and listened to`() {
        store.unreadable(2)
        val ended = liveRun().run()
        assertTrue(ended is LiveEnd.Ended)
        assertEquals(listOf(500L, 500L), waits)
        assertEquals(1, core.listened.size)
        assertEquals(0, unreadable)
    }

    @Test
    fun `unreadable for long, it says so once and keeps reading with growing waits`() {
        store.unreadable(LiveRun.FIRST_READS + 10)
        val ended = liveRun().run()
        assertTrue(ended is LiveEnd.Ended)
        assertEquals(1, unreadable)
        assertEquals(
            listOf(500L, 500L, 500L, 2_000L, 4_000L, 8_000L, 16_000L, 32_000L, 64_000L, 128_000L, 256_000L) +
                List(3) { 300_000L },
            waits,
        )
        assertEquals(1, core.listened.size)
        assertEquals(0, store.cleared)
    }

    @Test
    fun `ended while it waits to read, it ends without listening`() {
        store.unreadable(Int.MAX_VALUE)
        lateinit var run: LiveRun
        run =
            liveRun { ms ->
                waits += ms
                if (waits.size == 6) run.end()
            }
        assertEquals(LiveEnd.Nothing, run.run())
        assertEquals(6, waits.size)
        assertEquals(emptyList<Any>(), core.listened)
    }

    @Test
    fun `its own wait ends at once when the run is ended`() {
        store.unreadable(Int.MAX_VALUE)
        val run = liveRun(pause = null)
        var ended: LiveEnd? = null
        val thread = Thread { ended = run.run() }.apply { start() }
        // Into the waits, which grow to minutes.
        Thread.sleep(3_000)
        assertTrue(thread.isAlive)
        run.end()
        thread.join(2_000)
        assertEquals(LiveEnd.Nothing, ended)
    }
}
