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
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.withSymbols

/**
 * The pane's [text] as the terminal shows it, never wrapped: its widest line
 * — the pane's width, which the agents' full-width rules fill — fits the
 * screen's width; a pinch zooms in, a drag moves, a double tap switches between the full width and a readable size.
 * Laid out once per text, at one size, and drawn on one canvas scaled to fit:
 * measured as drawn, wide glyphs (box rules, icons) included. Zooming and
 * moving only redraw.
 */
@Composable
fun PaneText(
    text: String,
    view: PaneView,
    modifier: Modifier = Modifier,
) {
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val layout =
        remember(text) {
            measurer.measure(
                withSymbols(text),
                TextStyle(
                    fontFamily = FontFamily.Monospace,
                    fontSize = LAID_OUT_AT.sp,
                    lineHeight = LINE_HEIGHT.em,
                    color = Honey.text,
                ),
                softWrap = false,
            )
        }
    val current by rememberUpdatedState(layout)
    Canvas(
        modifier
            .clipToBounds()
            .semantics { this.text = AnnotatedString(text) }
            .pointerInput(view) {
                detectTransformGestures { centroid, pan, zoomBy, _ ->
                    val fit =
                        size.width /
                            current.size.width
                                .coerceAtLeast(1)
                                .toFloat()
                    val content = Size(current.size.width * fit, current.size.height * fit)
                    view.transform(centroid, pan, zoomBy, content, Size(size.width.toFloat(), size.height.toFloat()))
                }
            }.pointerInput(view) {
                detectTapGestures(onDoubleTap = {
                    // The zoom at which the text is READABLE sp: it is laid out at LAID_OUT_AT and fitted to the width.
                    view.toggle(READABLE / LAID_OUT_AT * current.size.width / size.width.coerceAtLeast(1))
                })
            },
    ) {
        val factor = size.width / layout.size.width.coerceAtLeast(1) * view.zoom
        val height = layout.size.height * factor
        val top = if (height <= size.height) 0f else size.height - height + view.up
        translate(-view.x, top) {
            scale(factor, Offset.Zero) { drawText(layout) }
        }
    }
}

/** The size the text is laid out at, before it is scaled to the screen. */
private const val LAID_OUT_AT = 12f

/** The size, in sp, a double tap zooms to: small, still readable on a phone. */
private const val READABLE = 11f

/** The lines' height, in font sizes: close, as in a terminal. */
private const val LINE_HEIGHT = 1.2f
