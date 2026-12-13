@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.CoroutineContext

/**
 * Runs what is due on the test's clock until [done], for work that returns
 * from a blocking call on a real thread (a fake that waits as the core does);
 * fails after five seconds of real time, saying [what].
 */
fun TestScope.until(
    what: String,
    done: () -> Boolean,
) {
    val end = System.nanoTime() + 5_000_000_000L
    runCurrent()
    while (!done()) {
        check(System.nanoTime() < end) { "never: $what" }
        Thread.sleep(2)
        runCurrent()
    }
}

/**
 * Runs blocking calls on [threads], as io does, and knows when none of them is
 * still running. Once [idle], each coroutine they ran for has been handed back
 * to its own dispatcher: on the test's clock the next [runCurrent] continues
 * it, and time advanced from here finds the delays it goes on to start.
 */
class BlockingCalls(
    private val threads: CoroutineDispatcher,
) : CoroutineDispatcher() {
    private val running = AtomicInteger()

    val idle: Boolean get() = running.get() == 0

    override fun dispatch(
        context: CoroutineContext,
        block: Runnable,
    ) {
        running.incrementAndGet()
        threads.dispatch(context) {
            try {
                block.run()
            } finally {
                running.decrementAndGet()
            }
        }
    }
}
