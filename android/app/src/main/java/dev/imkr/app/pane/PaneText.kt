package dev.imkr.app.pane

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.withSymbols
import uniffi.imkr_mobile.PaneFit

/**
 * The pane's [text] as the terminal shows it, never wrapped. With
 * [phoneSize] the pane has the phone's size: the text is drawn at the size
 * the area's columns and rows were counted at ([onFit]), so the pane's width
 * is the screen's. Without, its widest line — the pane's width, which the
 * agents' full-width rules fill — fits the screen's width. A pinch zooms in,
 * a drag moves; a double tap switches between the full width and a readable
 * size, or with [phoneSize] back to the size it was laid out at.
 * Laid out once per text, at one size, and drawn on one canvas scaled to fit:
 * measured as drawn, wide glyphs (box rules, icons) included. Zooming and
 * moving only redraw.
 */
@Composable
fun PaneText(
    text: String,
    view: PaneView,
    phoneSize: Boolean,
    onFit: (PaneFit) -> Unit,
    modifier: Modifier = Modifier,
) {
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val layout = remember(text) { measurer.measure(withSymbols(text), STYLE, softWrap = false) }
    val cell = remember(measurer) { measurer.cell() }
    val current by rememberUpdatedState(layout)
    val fitsWidth by rememberUpdatedState(!phoneSize)
    val reportFit by rememberUpdatedState(onFit)
    Canvas(
        modifier
            .clipToBounds()
            .onSizeChanged { reportFit(phoneFit(it.toSize(), cell)) }
            .semantics { this.text = AnnotatedString(text) }
            .pointerInput(view) {
                detectTransformGestures { centroid, pan, zoomBy, _ ->
                    val base = base(fitsWidth, size.width.toFloat(), current.size.width)
                    val content = Size(current.size.width * base, current.size.height * base)
                    view.transform(centroid, pan, zoomBy, content, Size(size.width.toFloat(), size.height.toFloat()))
                }
            }.pointerInput(view) {
                detectTapGestures(onDoubleTap = {
                    // The zoom at which the text is READABLE sp: it is laid out at LAID_OUT_AT and fitted to the width.
                    val readable = READABLE / LAID_OUT_AT * current.size.width / size.width.coerceAtLeast(1)
                    view.toggle(if (fitsWidth) readable else 1f)
                })
            },
    ) {
        val factor = base(!phoneSize, size.width, layout.size.width) * view.zoom
        val height = layout.size.height * factor
        val top = if (height <= size.height) 0f else size.height - height + view.up
        translate(-view.x, top) {
            scale(factor, Offset.Zero) { drawText(layout) }
        }
    }
}

/**
 * How much the text, [laidOut] pixels wide, is scaled at zoom 1 in a [width]
 * pixels wide area: to fill its width, or with the phone's size not at all.
 */
private fun base(
    fitsWidth: Boolean,
    width: Float,
    laidOut: Int,
): Float = if (fitsWidth) width / laidOut.coerceAtLeast(1) else 1f

/** One character's width and one line's height as [STYLE] draws them, measured over many. */
private fun TextMeasurer.cell(): Size {
    val block = measure(List(CELLS) { "M".repeat(CELLS) }.joinToString("\n"), STYLE, softWrap = false)
    return Size(block.size.width / CELLS.toFloat(), block.size.height / CELLS.toFloat())
}

private const val CELLS = 50

/**
 * The size the text is laid out at, before it is scaled to the screen; with
 * the phone's size the size it is shown at: readable on a phone.
 */
private const val LAID_OUT_AT = 12f

/** The size, in sp, a double tap zooms to: small, still readable on a phone. */
private const val READABLE = 11f

/** The lines' height, in font sizes: close, as in a terminal. */
private const val LINE_HEIGHT = 1.2f

private val STYLE =
    TextStyle(
        fontFamily = FontFamily.Monospace,
        fontSize = LAID_OUT_AT.sp,
        lineHeight = LINE_HEIGHT.em,
        color = Honey.text,
    )
