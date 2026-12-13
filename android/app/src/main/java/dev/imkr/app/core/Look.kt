package dev.imkr.app.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.ProducerScope
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.imkr_mobile.State
import kotlin.time.Duration

/** What a look at the machine's state came to, or that one was asked for. */
sealed interface Look {
    /** Asked for by hand: an answer follows. */
    data object Asking : Look

    data class Answered(
        val answer: Answer<State>,
    ) : Look
}

/**
 * The machine's state for as long as it is collected: watched live, each
 * change as the machine sends it; a machine too old for that is asked every
 * [pollEvery]. When watching fails it says why and tries again after
 * [pollEvery]. [nudges] ask at once (pull to refresh, after a change made
 * here), announced by [Look.Asking]. With [ageEvery] the state is shown
 * again that often while it does not change, so the agents' ages count on.
 * It ends after the machine said this device is not paired.
 */
fun Client.states(
    io: CoroutineDispatcher,
    pollEvery: Duration,
    nudges: ReceiveChannel<Unit>,
    ageEvery: Duration? = null,
): Flow<Look> =
    channelFlow {
        // Waits [pollEvery], or less when asked for by hand: the next round answers it.
        suspend fun rest() {
            if (withTimeoutOrNull(pollEvery) { nudges.receive() } != null) send(Look.Asking)
        }
        var live = true
        while (true) {
            if (live) {
                when (watch(this@states, io, ageEvery, nudges)) {
                    // Asked for at once instead.
                    Watched.TooOld -> live = false

                    Watched.Unpaired -> return@channelFlow

                    Watched.Ended -> rest()
                }
            } else {
                if (ask(this@states, io)) return@channelFlow
                rest()
            }
        }
    }

/** How watching ended: failed or stopped, the machine too old, or this device not paired. */
private enum class Watched { Ended, TooOld, Unpaired }

/** Asks for the state once and sends the answer; true if this device is not paired. */
private suspend fun ProducerScope<Look>.ask(
    client: Client,
    io: CoroutineDispatcher,
): Boolean {
    val answer = withContext(io) { asking { client.state() } }
    send(Look.Answered(answer))
    return answer is Answer.Err && answer.problem == Problem.NotPaired
}

/** Watches the state until it fails; meanwhile [nudges] ask at once, and [ageEvery] shows it aged. */
private suspend fun ProducerScope<Look>.watch(
    client: Client,
    io: CoroutineDispatcher,
    ageEvery: Duration?,
    nudges: ReceiveChannel<Unit>,
): Watched {
    val feed = client.watchState()
    try {
        return coroutineScope {
            // The screen gone: `stop` ends a `next` that waits for the machine.
            val stopping =
                launch {
                    try {
                        awaitCancellation()
                    } finally {
                        feed.stop()
                    }
                }
            val aging =
                ageEvery?.let { every ->
                    launch {
                        while (true) {
                            delay(every)
                            withContext(io) { feed.current() }?.let { send(Look.Answered(Answer.Ok(it))) }
                        }
                    }
                }
            val asking =
                launch {
                    while (true) {
                        nudges.receive()
                        send(Look.Asking)
                        ask(client, io)
                    }
                }
            val ended = follow(io, feed)
            aging?.cancel()
            asking.cancel()
            stopping.cancel()
            ended
        }
    } finally {
        withContext(NonCancellable + io) { feed.close() }
    }
}

/** Sends each state [feed] gives until it ends. */
private suspend fun ProducerScope<Look>.follow(
    io: CoroutineDispatcher,
    feed: StateFeed,
): Watched {
    var ended: Watched? = null
    while (ended == null) {
        when (val answer = withContext(io) { asking { feed.next() } }) {
            is Answer.Ok -> {
                val state = answer.value
                if (state == null) ended = Watched.Ended else send(Look.Answered(Answer.Ok(state)))
            }

            is Answer.Err -> {
                val problem = answer.problem
                ended =
                    if (problem is Problem.Server && problem.status == TOO_OLD) {
                        Watched.TooOld
                    } else {
                        send(Look.Answered(answer))
                        if (problem == Problem.NotPaired) Watched.Unpaired else Watched.Ended
                    }
            }
        }
    }
    return ended
}

/** A machine without /api/state/live answers it with Not Found. */
private const val TOO_OLD = 404
