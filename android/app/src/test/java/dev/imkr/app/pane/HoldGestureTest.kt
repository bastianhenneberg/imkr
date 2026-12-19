package dev.imkr.app.pane

import org.junit.Assert.assertEquals
import org.junit.Test

/** One press on the microphone, as numbers: where the finger went and for how long. */
class HoldGestureTest {
    private val gesture = HoldGesture(lockAt = LOCK, cancelAt = CANCEL, tapMillis = TAP)

    /** The steps a press says, from going down to [rest]. */
    private fun press(rest: HoldGesture.() -> List<DictateStep?>): List<DictateStep> =
        (listOf(gesture.down()) + gesture.rest()).filterNotNull()

    @Test
    fun `held and let go, it records and stops`() {
        assertEquals(
            listOf(DictateStep.Start, DictateStep.Stop),
            press { listOf(move(3f, -10f), move(-20f, -40f), up(TAP + 500)) },
        )
    }

    @Test
    fun `slid up while held, it locks, and letting go says nothing more`() {
        assertEquals(
            listOf(DictateStep.Start, DictateStep.Lock),
            press { listOf(move(0f, -40f), move(-5f, -LOCK), move(-CANCEL, -LOCK), up(TAP + 2000), takenAway()) },
        )
    }

    @Test
    fun `tapped, it starts locked, and a second tap is the stop button's`() {
        assertEquals(listOf(DictateStep.Start, DictateStep.Lock), press { listOf(up(TAP - 1)) })
    }

    @Test
    fun `slid left while held, the recording is thrown away, even if slid up after`() {
        assertEquals(
            listOf(DictateStep.Start, DictateStep.Cancel),
            press { listOf(move(-CANCEL, 0f), move(-CANCEL, -LOCK), up(TAP + 500)) },
        )
    }

    /** The home button or the power key cancels the press, at times before the app leaves (#1917). */
    @Test
    fun `taken away while held, what was said is kept, not thrown away`() {
        assertEquals(listOf(DictateStep.Start, DictateStep.Leave), press { listOf(move(0f, -10f), takenAway()) })
        // Slid left first, it stays thrown away: taken away after that says nothing more.
        val slid = HoldGesture(lockAt = LOCK, cancelAt = CANCEL, tapMillis = TAP)
        assertEquals(
            listOf(DictateStep.Start, DictateStep.Cancel),
            listOfNotNull(slid.down(), slid.move(-CANCEL, 0f), slid.takenAway()),
        )
    }

    @Test
    fun `slid down or right, it keeps recording until let go`() {
        assertEquals(
            listOf(DictateStep.Start, DictateStep.Stop),
            press { listOf(move(CANCEL * 2, LOCK * 2), up(TAP)) },
        )
    }

    private companion object {
        const val LOCK = 150f
        const val CANCEL = 200f
        const val TAP = 400L
    }
}
