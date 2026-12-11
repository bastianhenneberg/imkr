package dev.imkr.app.notify

import dev.imkr.app.core.Core
import dev.imkr.app.core.Live
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import uniffi.imkr_mobile.LiveException
import uniffi.imkr_mobile.Paired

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
 * through [status] (with the machine's name). Its blocking calls are not for
 * the main thread.
 */
class LiveRun(
    private val store: PairingStore,
    private val notices: NoticeStore,
    private val core: Core,
    private val notifier: Notifier,
    private val status: (String, LiveStatus) -> Unit,
) {
    /** Guards [live]: [end] never stops a connection that is closed. */
    private val lock = Any()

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
        return synchronized(lock) {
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
            LiveLoop(notices, notifier) { now -> if (!ended) status(machine, now) }.run(machine, opened)
        } finally {
            // Out of reach of end() before it is closed: a closed one cannot be stopped.
            synchronized(lock) { live = null }
            opened.close()
        }

    private fun paired(): Paired? = (store.load() as? Stored.Found)?.paired

    /** A network came: the connection tries again now. */
    fun retryNow() {
        synchronized(lock) { live?.retryNow() }
    }

    /** Ends the run: a waiting `next()` returns. */
    fun end() {
        synchronized(lock) {
            ended = true
            live?.stop()
        }
    }
}
