@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent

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
