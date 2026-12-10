package dev.imkr.app.pane

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import org.junit.Assert.assertEquals
import org.junit.Test

class PaneViewTest {
    /** Text 1000 px wide (fitted to the screen) and 3000 high, on a screen 1000 × 1500. */
    private val content = Size(1000f, 3000f)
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
    fun `a double tap switches between the full width and readable`() {
        val view = PaneView()
        view.toggle(readable = 3.5f)
        // Readable, at the left edge and the bottom line.
        assertEquals(listOf(3.5f, 0f, 0f), listOf(view.zoom, view.x, view.up))
        view.transform(Offset(100f, 100f), Offset(-50f, 30f), 1f, content, viewport)
        view.toggle(readable = 3.5f)
        assertEquals(listOf(1f, 0f, 0f), listOf(view.zoom, view.x, view.up))
    }

    @Test
    fun `a pane readable at its full width stays there`() {
        val view = PaneView()
        view.toggle(readable = 0.8f)
        assertEquals(1f, view.zoom)
    }
}
