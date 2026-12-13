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
 * How a pane's text is shown: [zoom] times the readable size it is laid out
 * at, moved [x] from its left edge and [up] from its bottom line, in pixels
 * on screen. The bottom line stays in view as lines come in. Below zoom 1
 * only as far as the whole width: the overview.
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
     * [content] pixels at the readable size in a [viewport]: the point under
     * the fingers stays under them, and the text does not leave the screen.
     * Returns how far a drag went past the text's top (positive) or bottom
     * (negative), in pixels on screen: what the text does not hold, for a
     * program that scrolls its own (a full screen agent). None while pinching.
     */
    fun transform(
        centroid: Offset,
        pan: Offset,
        zoomBy: Float,
        content: Size,
        viewport: Size,
    ): Float {
        val now = zoom
        val next = (now * zoomBy).coerceIn(overview(content, viewport), MAX_ZOOM)
        // The text's point under the fingers, at the readable size.
        val atX = (x + centroid.x) / now
        val fromTop = (content.height * now - up - (viewport.height - centroid.y)) / now
        zoom = next
        x = (atX * next - centroid.x - pan.x).coerceIn(0f, maxOf(0f, content.width * next - viewport.width))
        val wanted = content.height * next - fromTop * next - (viewport.height - centroid.y) + pan.y
        up = wanted.coerceIn(0f, maxUp(content, viewport))
        return if (zoomBy == 1f) wanted - up else 0f
    }

    /**
     * New text came while reading above the bottom line: [added] lines
     * further down than before, each [line] pixels high at the readable
     * size. The lines being read stay where they are; reading at the
     * bottom line, the view follows it as before.
     */
    fun follow(
        added: Int,
        line: Float,
        content: Size,
        viewport: Size,
    ) {
        if (up <= 0f || added == 0) return
        up = (up + added * line * zoom).coerceIn(0f, maxUp(content, viewport))
    }

    /**
     * The cursor is [left] to [right] pixels from the text's left edge at the
     * readable size, in text [content] pixels wide in a [viewport]: moved
     * sideways just enough to show it, where typing shows. Only at the
     * bottom line: reading further up, the view stays where it is.
     */
    fun reveal(
        left: Float,
        right: Float,
        content: Size,
        viewport: Size,
    ) {
        if (up > 0f || viewport.width <= 0f) return
        val margin = minOf(viewport.width / REVEAL_MARGIN_PART, (right - left) * zoom * REVEAL_MARGIN_CELLS)
        val shown =
            when {
                left * zoom < x -> left * zoom - margin
                right * zoom > x + viewport.width -> right * zoom + margin - viewport.width
                else -> return
            }
        x = shown.coerceIn(0f, maxOf(0f, maxOf(content.width, right) * zoom - viewport.width + margin))
    }

    /** Back to the bottom line, at the same zoom and place sideways. */
    fun toEnd() {
        up = 0f
    }

    private fun maxUp(
        content: Size,
        viewport: Size,
    ): Float = maxOf(0f, content.height * zoom - viewport.height)

    /**
     * A double tap on text of [content] pixels at the readable size in a
     * [viewport]: to the overview, the whole width on screen; from the
     * overview back to the readable size. Either way at the left edge and the
     * bottom line, where an agent's prompt and cursor are. Text that fits only
     * goes back there.
     */
    fun toggle(
        content: Size,
        viewport: Size,
    ) {
        val overview = overview(content, viewport)
        zoom = if (zoom > overview) overview else 1f
        x = 0f
        up = 0f
    }

    /** Back to the readable size, the left edge and the bottom line. */
    fun reset() {
        zoom = 1f
        x = 0f
        up = 0f
    }

    companion object {
        const val MAX_ZOOM = 8f

        /** Revealed, the cursor keeps this many cells to the screen's edge... */
        private const val REVEAL_MARGIN_CELLS = 4f

        /** ...but never more than this part of the screen. */
        private const val REVEAL_MARGIN_PART = 4f

        /** The zoom at which text of [content] pixels fits the [viewport]'s width; never above 1. */
        private fun overview(
            content: Size,
            viewport: Size,
        ): Float = (viewport.width / content.width.coerceAtLeast(1f)).coerceAtMost(1f)

        val Saver = listSaver<PaneView, Float>({ listOf(it.zoom, it.x, it.up) }, { PaneView(it[0], it[1], it[2]) })
    }
}

/** A [PaneView] that survives a rotation: the place in the text stays. */
@Composable
fun rememberPaneView(): PaneView = rememberSaveable(saver = PaneView.Saver) { PaneView() }
