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
