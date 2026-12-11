package dev.imkr.app.notify

import dev.imkr.app.core.Core
import dev.imkr.app.core.Live
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import uniffi.imkr_mobile.LiveException
import uniffi.imkr_mobile.Paired
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/** What a [LiveRun] says while it runs. */
interface LiveReport {
    /** How the connection to [machine] is. */
    fun status(
        machine: String,
        now: LiveStatus,
    )

    /** The pairing cannot be read yet: said once, while it keeps reading. */
    fun unreadable()
}

/** How a [LiveRun] ended. */
sealed interface LiveEnd {
    /** Not paired, notifications off, or ended before it listened: nothing to say. */
    data object Nothing : LiveEnd

    /** The connection to [machine] ended, [why]. */
    data class Ended(
        val machine: String,
        val why: LiveException,
    ) : LiveEnd
}

/**
 * What the live service's thread does: reads the pairing, listens to the
 * machine until the connection ends or [end] is called, and says how it is
 * through [report]. Its blocking calls are not for the main thread.
 *
 * A pairing that cannot be read is read again, as the app does: four reads
 * [FIRST_WAIT_MS] apart, then on with a wait that doubles from
 * [SECOND_WAIT_MS] up to [LONGEST_WAIT_MS], until it reads or the run is
 * ended. It is never given up on, and never deleted here.
 */
class LiveRun(
    private val store: PairingStore,
    private val notices: NoticeStore,
    private val core: Core,
    private val notifier: Notifier,
    private val report: LiveReport,
    /** Waits up to this many milliseconds, or until [end]; by default on the run's own lock. */
    private val pause: ((Long) -> Unit)? = null,
) {
    /** Guards [live]: [end] never stops a connection that is closed; a wait to read waits on it. */
    private val lock = ReentrantLock()

    /** Signalled by [end]: a wait to read the pairing ends. */
    private val endedNow = lock.newCondition()

    private var live: Live? = null

    @Volatile var ended = false
        private set

    fun run(): LiveEnd {
        val paired = paired() ?: return LiveEnd.Nothing
        return opened(paired)?.let { LiveEnd.Ended(paired.machine, listen(paired.machine, it)) } ?: LiveEnd.Nothing
    }

    /** The connection to [paired]'s machine, while notifications are on and the run not ended. */
    private fun opened(paired: Paired): Live? {
        val choice = notices.load()
        if (!choice.on) return null
        val opened = core.listen(paired, choice.kinds.toList(), notices.after(paired.machine))
        return lock.withLock {
            if (ended) opened.close() else live = opened
            opened.takeUnless { ended }
        }
    }

    /** Reads [opened] until it ends, and closes it: why it ended. */
    private fun listen(
        machine: String,
        opened: Live,
    ): LiveException =
        try {
            LiveLoop(notices, notifier) { now -> if (!ended) report.status(machine, now) }.run(machine, opened)
        } finally {
            // Out of reach of end() before it is closed: a closed one cannot be stopped.
            lock.withLock { live = null }
            opened.close()
        }

    /** The pairing, read again while it cannot be read; `null` when there is none, or when ended. */
    private fun paired(): Paired? {
        var reads = 0
        var wait = FIRST_WAIT_MS
        var stored = store.load()
        while (stored == Stored.Lost && !ended) {
            reads++
            if (reads == FIRST_READS) {
                report.unreadable()
                wait = SECOND_WAIT_MS
            } else if (reads > FIRST_READS) {
                wait = (wait * 2).coerceAtMost(LONGEST_WAIT_MS)
            }
            waitFor(wait)
            if (!ended) stored = store.load()
        }
        return (stored as? Stored.Found)?.paired?.takeUnless { ended }
    }

    private fun waitFor(ms: Long) {
        val pause = pause
        if (pause != null) {
            pause(ms)
        } else {
            lock.withLock { if (!ended) endedNow.await(ms, TimeUnit.MILLISECONDS) }
        }
    }

    /** A network came: the connection tries again now. */
    fun retryNow() {
        lock.withLock { live?.retryNow() }
    }

    /** Ends the run: a waiting `next()` returns, and so does a wait to read the pairing. */
    fun end() {
        lock.withLock {
            ended = true
            live?.stop()
            endedNow.signalAll()
        }
    }

    companion object {
        /** How often the pairing is read [FIRST_WAIT_MS] apart before the waits grow. */
        const val FIRST_READS = 4

        const val FIRST_WAIT_MS = 500L

        /** The first of the growing waits; each next one is twice as long. */
        const val SECOND_WAIT_MS = 2_000L

        const val LONGEST_WAIT_MS = 300_000L
    }
}
