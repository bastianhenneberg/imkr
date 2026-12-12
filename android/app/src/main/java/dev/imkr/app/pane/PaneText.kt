package dev.imkr.app.pane

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.PaneFit

/**
 * The pane's [text] as the terminal shows it ([paneText]: in its colours),
 * never wrapped, at a readable size: a drag moves it, sideways too, a pinch zooms, a double tap shows the
 * whole width and, again, the readable size at the left edge and the bottom
 * line. With "Phone size" the pane is as wide as the screen at that size
 * ([onFit] tells the columns and rows that fit); without, it keeps the
 * computer's width and is wider than the screen.
 * A drag past the text's top or bottom turns [onWheel] (notches, positive
 * up), one notch per line: a full screen agent scrolls its own transcript,
 * which the text does not hold. New text does not move the lines being
 * read; at the bottom line the view follows it.
 * Laid out once per text, at one size, and drawn on one canvas: measured as
 * drawn, wide glyphs (box rules, icons) included. Zooming and moving only
 * redraw.
 */
@Composable
fun PaneText(
    text: AnnotatedString,
    view: PaneView,
    onFit: (PaneFit) -> Unit,
    onWheel: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val layout = remember(text) { measurer.measure(text, STYLE, softWrap = false) }
    val cell = remember(measurer) { measurer.cell() }
    val current by rememberUpdatedState(layout)
    val reportFit by rememberUpdatedState(onFit)
    val wheel by rememberUpdatedState(onWheel)
    val notches = remember(view) { Notches { cell.height * view.zoom } }
    val lines = remember(text) { text.text.lines() }
    val seen = remember { Seen(lines) }
    // Before this text is drawn: the lines being read stay where they are.
    SideEffect {
        if (seen.lines !== lines) {
            val line = cell.height
            val fromBottom = (view.up / (line * view.zoom)).toInt()
            linesAdded(seen.lines, lines, fromBottom, READ_WINDOW)?.let {
                view.follow(it, line, layout.size.toSize(), seen.viewport)
            }
            seen.lines = lines
        }
    }
    Canvas(
        modifier
            .clipToBounds()
            .onSizeChanged {
                seen.viewport = it.toSize()
                reportFit(phoneFit(it.toSize(), cell))
            }.semantics { this.text = AnnotatedString(text.text) }
            .pointerInput(view) {
                detectTransformGestures { centroid, pan, zoomBy, _ ->
                    val past = view.transform(centroid, pan, zoomBy, current.size.toSize(), size.toSize())
                    notches.take(past).takeIf { it != 0 }?.let(wheel)
                }
            }.pointerInput(view) {
                detectTapGestures(onDoubleTap = { view.toggle(current.size.toSize(), size.toSize()) })
            },
    ) {
        val height = layout.size.height * view.zoom
        val top = if (height <= size.height) 0f else size.height - height + view.up
        translate(-view.x, top) {
            scale(view.zoom, Offset.Zero) { drawText(layout) }
        }
    }
}

/** The lines last drawn and the size they were drawn in, to keep the place in them. */
private class Seen(
    var lines: List<String>,
) {
    var viewport = Size.Zero
}

/** The lines looked for again when new text comes: enough to be sure, few to be quick. */
private const val READ_WINDOW = 5

/** One character's width and one line's height as [STYLE] draws them, measured over many. */
private fun TextMeasurer.cell(): Size {
    val block = measure(List(CELLS) { "M".repeat(CELLS) }.joinToString("\n"), STYLE, softWrap = false)
    return Size(block.size.width / CELLS.toFloat(), block.size.height / CELLS.toFloat())
}

private const val CELLS = 50

/** The size the text is laid out and read at, in sp: readable on a phone. */
private const val LAID_OUT_AT = 12f

/** The lines' height, in font sizes: close, as in a terminal. */
private const val LINE_HEIGHT = 1.2f

private val STYLE =
    TextStyle(
        fontFamily = TerminalFont,
        fontSize = LAID_OUT_AT.sp,
        lineHeight = LINE_HEIGHT.em,
        color = Honey.text,
    )
