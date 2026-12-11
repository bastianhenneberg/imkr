package dev.imkr.app.pairing

import dev.imkr.app.FakeStore
import dev.imkr.app.pairedOverTls
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.Paired
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

class SharedPairingStoreTest {
    /**
     * A Keystore that, like a secure chip with one operation at a time, fails
     * a read that overlaps another: the pairing reads as unreadable.
     */
    private class OneAtATime(
        private val paired: Paired,
    ) : PairingStore {
        private val inside = AtomicInteger()

        override fun load(): Stored {
            val overlapped = inside.incrementAndGet() > 1
            Thread.sleep(2)
            inside.decrementAndGet()
            return if (overlapped) Stored.Lost else Stored.Found(paired)
        }

        override fun save(paired: Paired) = Unit

        override fun clear() = Unit
    }

    @Test
    fun `the screen and the live service reading at once both find the pairing`() {
        // After an update both start together: two readers, many reads each.
        val store = SharedPairingStore(OneAtATime(pairedOverTls()))
        val start = CountDownLatch(1)
        val lost = AtomicInteger()
        val readers =
            List(2) {
                thread {
                    start.await()
                    repeat(READS) { if (store.load() == Stored.Lost) lost.incrementAndGet() }
                }
            }
        start.countDown()
        readers.forEach(Thread::join)
        assertEquals(0, lost.get())
    }

    @Test
    fun `once read, a later failing read does not take the pairing away`() {
        // The live service reads it; the screen's read would fail.
        val disk = FakeStore(Stored.Found(pairedOverTls()))
        val store = SharedPairingStore(disk)
        assertEquals(Stored.Found(pairedOverTls()), store.load())
        disk.unreadable(4)
        repeat(4) { assertEquals(Stored.Found(pairedOverTls()), store.load()) }
    }

    @Test
    fun `an unreadable pairing is read from disk again each time`() {
        val disk = FakeStore(Stored.Found(pairedOverTls()), unreadable = 2)
        val store = SharedPairingStore(disk)
        assertEquals(Stored.Lost, store.load())
        assertEquals(Stored.Lost, store.load())
        assertEquals(Stored.Found(pairedOverTls()), store.load())
        assertEquals(3, disk.reads)
    }

    @Test
    fun `a new pairing replaces the one read, and clearing forgets it`() {
        val disk = FakeStore(Stored.Found(pairedOverTls()))
        val store = SharedPairingStore(disk)
        store.load()
        val next = pairedOverTls().copy(name = "Pixel 9-2")
        store.save(next)
        assertEquals(Stored.Found(next), store.load())
        store.clear()
        assertEquals(Stored.Nothing, store.load())
        assertEquals(1, disk.cleared)
    }

    private companion object {
        const val READS = 200
    }
}
