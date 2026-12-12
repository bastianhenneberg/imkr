package dev.imkr.app.pane

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ScrollbackTest {
    private fun lines(range: IntRange) = range.map { "line $it" }

    @Test
    fun `lines read stay found when new ones come in below and old ones leave at the top`() {
        // 200 lines held, read 10 above the bottom; three more came, three left.
        assertEquals(3, linesAdded(lines(1..200), lines(4..203), fromBottom = 10, window = 5))
    }

    @Test
    fun `nothing new, nothing moved`() {
        assertEquals(0, linesAdded(lines(1..50), lines(1..50), fromBottom = 7, window = 5))
    }

    @Test
    fun `lines that are gone are not looked for forever`() {
        assertNull(linesAdded(lines(1..50), lines(300..349), fromBottom = 7, window = 5))
        assertNull(linesAdded(lines(1..5), lines(1..5), fromBottom = 9, window = 5))
    }

    @Test
    fun `a line that repeats is told apart by the lines around it`() {
        val before = listOf("a", "$ ls", "b", "$ ls", "c")
        val after = before + listOf("$ ls", "d")
        // Read at "b" (2 above the bottom): it moved 2 down, not to the next "$ ls".
        assertEquals(2, linesAdded(before, after, fromBottom = 2, window = 2))
    }

    @Test
    fun `a drag past the edge turns a notch per step, the rest waits`() {
        val notches = Notches { 10f }
        assertEquals(0, notches.take(6f))
        assertEquals(1, notches.take(6f))
        assertEquals(2, notches.take(23f))
        // The other way starts afresh: what was left upwards does not count.
        assertEquals(0, notches.take(-9f))
        assertEquals(-1, notches.take(-2f))
        assertEquals(0, notches.take(0f))
    }
}
