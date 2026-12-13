package dev.imkr.app.sessions

import androidx.compose.runtime.MonotonicFrameClock
import androidx.compose.runtime.mutableIntStateOf
import dev.imkr.app.ui.Glyphs
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SpinnerTest {
    /** A screen drawing a frame every [FRAME_MS] of the test's time; the frames asked for, counted. */
    @OptIn(ExperimentalCoroutinesApi::class)
    private class Frames(
        private val test: TestScope,
    ) : MonotonicFrameClock {
        var asked = 0

        override suspend fun <R> withFrameNanos(onFrame: (Long) -> R): R {
            // The screen's next frame, at the test's time.
            delay(FRAME_MS - test.currentTime % FRAME_MS)
            asked++
            return onFrame(test.currentTime * NANOS_PER_MS)
        }
    }

    @Test
    fun `the spinner turns through its glyphs, waking for a frame only when the next is due`() =
        runTest {
            val clock = Frames(this)
            val frame = mutableIntStateOf(0)
            val turning = launch(clock) { turn(frame) }
            val seen = mutableListOf<Int>()
            // It starts at the first frame; looked at halfway through each glyph's time from there.
            delay(FRAME_MS + Glyphs.SPINNER_FRAME_MS / 2)
            repeat(Glyphs.SPINNER.size) {
                seen += frame.intValue
                delay(Glyphs.SPINNER_FRAME_MS)
            }
            turning.cancel()
            // Each glyph in turn, a frame late at most.
            assertEquals("${clock.asked} frames", Glyphs.SPINNER.indices.toList(), seen)
            // Not every frame of the screen: about one for each glyph.
            assertTrue("${clock.asked} frames", clock.asked <= Glyphs.SPINNER.size + 2)
        }

    private companion object {
        /** A 60 Hz screen's frame. */
        const val FRAME_MS = 16L
        const val NANOS_PER_MS = 1_000_000L
    }
}
