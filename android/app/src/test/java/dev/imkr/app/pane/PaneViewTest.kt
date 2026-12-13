package dev.imkr.app.pane

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import org.junit.Assert.assertEquals
import org.junit.Test

class PaneViewTest {
    /** Text 1000 px wide and 3000 high at the readable size, on a screen 1000 × 1500. */
    private val content = Size(1000f, 3000f)

    /** A pane three screens wide at the readable size: the computer's width. */
    private val wide = Size(3000f, 3000f)
    private val viewport = Size(1000f, 1500f)

    /** A cursor's block, one 20 px cell, [at] px from the left edge at the readable size. */
    private fun PaneView.revealAt(at: Float) = reveal(at, at + 20f, wide, viewport)

    @Test
    fun `at the bottom line the view moves sideways just enough to show the cursor`() {
        val view = PaneView()
        // In view: nothing moves.
        view.revealAt(500f)
        assertEquals(0f, view.x)
        // Right of the screen: moved so it shows, four cells to spare.
        view.revealAt(2000f)
        assertEquals(2000f + 20f + 80f - 1000f, view.x)
        // Back left of what is shown: moved back to it.
        view.revealAt(100f)
        assertEquals(20f, view.x)
        view.revealAt(0f)
        assertEquals(0f, view.x)
        // Past the widest line (blanks after a prompt): still shown.
        view.revealAt(3100f)
        assertEquals(3100f + 20f + 80f - 1000f, view.x)
    }

    @Test
    fun `reading further up, the view stays where it is`() {
        val view = PaneView()
        view.transform(Offset.Zero, Offset(0f, 300f), 1f, wide, viewport)
        assertEquals(300f, view.up)
        view.revealAt(2000f)
        assertEquals(0f, view.x)
    }

    @Test
    fun `zoomed, the cursor is shown where it is drawn`() {
        val view = PaneView()
        // Pinched at the bottom left corner: still at the bottom line.
        view.transform(Offset(0f, 1500f), Offset.Zero, 2f, wide, viewport)
        assertEquals(listOf(2f, 0f, 0f), listOf(view.zoom, view.x, view.up))
        view.revealAt(600f)
        // Drawn at 1200 to 1240: moved to show it with four of its cells to spare.
        assertEquals(1240f + 160f - 1000f, view.x)
    }

    @Test
    fun `a pinch keeps the point under the fingers`() {
        val view = PaneView()
        view.transform(Offset(500f, 750f), Offset.Zero, 2f, content, viewport)
        assertEquals(2f, view.zoom)
        // The text's point at (500, 750) on screen is still there.
        assertEquals(500f, view.x)
        assertEquals(750f, view.up)
    }

    @Test
    fun `the text does not leave the screen`() {
        val view = PaneView()
        view.transform(Offset.Zero, Offset(5000f, -5000f), 1f, content, viewport)
        assertEquals(0f, view.x)
        assertEquals(0f, view.up)
        view.transform(Offset.Zero, Offset.Zero, 100f, content, viewport)
        assertEquals(PaneView.MAX_ZOOM, view.zoom)
        view.transform(Offset.Zero, Offset(-1e6f, 1e6f), 1f, content, viewport)
        assertEquals(1000f * PaneView.MAX_ZOOM - 1000f, view.x)
        assertEquals(3000f * PaneView.MAX_ZOOM - 1500f, view.up)
        view.transform(Offset.Zero, Offset.Zero, 0.01f, content, viewport)
        assertEquals(1f, view.zoom)
    }

    @Test
    fun `a pane wider than the screen is read at its size, moved sideways`() {
        val view = PaneView()
        view.transform(Offset.Zero, Offset(-500f, 0f), 1f, wide, viewport)
        assertEquals(listOf(1f, 500f), listOf(view.zoom, view.x))
        view.transform(Offset.Zero, Offset(-1e6f, 0f), 1f, wide, viewport)
        assertEquals(2000f, view.x)
    }

    @Test
    fun `a pinch zooms out no further than the whole width`() {
        val view = PaneView()
        view.transform(Offset.Zero, Offset.Zero, 0.01f, wide, viewport)
        assertEquals(1f / 3f, view.zoom)
    }

    @Test
    fun `a double tap switches between the overview and readable`() {
        val view = PaneView()
        view.transform(Offset(100f, 100f), Offset(-50f, 30f), 1f, wide, viewport)
        view.toggle(wide, viewport)
        // The whole width, at the left edge and the bottom line.
        assertEquals(listOf(1f / 3f, 0f, 0f), listOf(view.zoom, view.x, view.up))
        view.toggle(wide, viewport)
        assertEquals(listOf(1f, 0f, 0f), listOf(view.zoom, view.x, view.up))
        // Zoomed in, a double tap goes to the overview too.
        view.transform(Offset(100f, 100f), Offset.Zero, 2f, wide, viewport)
        view.toggle(wide, viewport)
        assertEquals(1f / 3f, view.zoom)
    }

    @Test
    fun `a pane that fits goes back to the readable size`() {
        val view = PaneView()
        view.toggle(content, viewport)
        assertEquals(1f, view.zoom)
        view.transform(Offset(100f, 100f), Offset(-50f, 30f), 3f, content, viewport)
        view.toggle(content, viewport)
        assertEquals(listOf(1f, 0f, 0f), listOf(view.zoom, view.x, view.up))
    }

    @Test
    fun `a drag past the top or the bottom is said, the text stays inside`() {
        val view = PaneView()
        // 1500 px of text above the screen: 1000 of the drag move it, 500 are past the top.
        assertEquals(0f, view.transform(Offset.Zero, Offset(0f, 1000f), 1f, content, viewport))
        assertEquals(500f, view.transform(Offset.Zero, Offset(0f, 1000f), 1f, content, viewport))
        assertEquals(1500f, view.up)
        assertEquals(-300f, view.transform(Offset.Zero, Offset(0f, -1800f), 1f, content, viewport))
        assertEquals(0f, view.up)
        // A screen that holds all of it: every drag is past an edge.
        val screen = Size(1000f, 900f)
        assertEquals(40f, view.transform(Offset.Zero, Offset(0f, 40f), 1f, screen, viewport))
        // Not while pinching.
        assertEquals(0f, view.transform(Offset.Zero, Offset(0f, 400f), 1.5f, screen, viewport))
    }

    @Test
    fun `new lines keep the place being read, at the bottom line the view follows`() {
        val view = PaneView()
        view.follow(added = 3, line = 20f, content = content, viewport = viewport)
        assertEquals(0f, view.up)
        view.transform(Offset.Zero, Offset(0f, 200f), 1f, content, viewport)
        view.follow(added = 3, line = 20f, content = content, viewport = viewport)
        assertEquals(260f, view.up)
        // No higher than the top of the text.
        view.follow(added = 1000, line = 20f, content = content, viewport = viewport)
        assertEquals(1500f, view.up)
        view.toEnd()
        assertEquals(listOf(1f, 0f, 0f), listOf(view.zoom, view.x, view.up))
    }
}
