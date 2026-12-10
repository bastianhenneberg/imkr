package dev.imkr.app.pane

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size

/**
 * How a pane's text is shown: [zoom] times the size at which its full width
 * fits the screen, moved [x] from its left edge and [up] from its bottom line,
 * in pixels on screen. The bottom line stays in view as lines come in.
 */
@Stable
class PaneView(
    zoom: Float = 1f,
    x: Float = 0f,
    up: Float = 0f,
) {
    var zoom by mutableFloatStateOf(zoom)
        private set
    var x by mutableFloatStateOf(x)
        private set
    var up by mutableFloatStateOf(up)
        private set

    /**
     * A pinch by [zoomBy] around [centroid] and a drag by [pan], over text of
     * [content] pixels at the fitted size in a [viewport]: the point under the
     * fingers stays under them, and the text does not leave the screen.
     */
    fun transform(
        centroid: Offset,
        pan: Offset,
        zoomBy: Float,
        content: Size,
        viewport: Size,
    ) {
        val now = zoom
        val next = (now * zoomBy).coerceIn(1f, MAX_ZOOM)
        // The text's point under the fingers, at the fitted size.
        val atX = (x + centroid.x) / now
        val fromTop = (content.height * now - up - (viewport.height - centroid.y)) / now
        zoom = next
        x = (atX * next - centroid.x - pan.x).coerceIn(0f, maxOf(0f, content.width * next - viewport.width))
        up =
            (content.height * next - fromTop * next - (viewport.height - centroid.y) + pan.y)
                .coerceIn(0f, maxOf(0f, content.height * next - viewport.height))
    }

    /**
     * A double tap: from the full width to [readable] times it, at the left
     * edge and the bottom line, where an agent's prompt and cursor are (the
     * pane's text comes without its cursor); from anything else, back to
     * the full width. Already readable at the full width, it stays there.
     */
    fun toggle(readable: Float) {
        if (zoom > 1f) {
            fit()
        } else {
            zoom = readable.coerceIn(1f, MAX_ZOOM)
            x = 0f
            up = 0f
        }
    }

    /** Back to the full width, the bottom line in view. */
    fun fit() {
        zoom = 1f
        x = 0f
        up = 0f
    }

    companion object {
        const val MAX_ZOOM = 8f

        val Saver = listSaver<PaneView, Float>({ listOf(it.zoom, it.x, it.up) }, { PaneView(it[0], it[1], it[2]) })
    }
}

/** A [PaneView] that survives a rotation: the place in the text stays. */
@Composable
fun rememberPaneView(): PaneView = rememberSaveable(saver = PaneView.Saver) { PaneView() }
