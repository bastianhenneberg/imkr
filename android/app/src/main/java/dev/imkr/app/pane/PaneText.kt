package dev.imkr.app.pane

import android.graphics.Typeface
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalFontFamilyResolver
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize
import dev.imkr.app.ui.Honey
import dev.imkr.app.ui.SymbolsFont
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneFit

/**
 * The pane's text ([shown]) as the terminal shows it,
 * never wrapped, at a readable size: a drag moves it, sideways too, a pinch zooms, a double tap shows the
 * whole width and, again, the readable size at the left edge and the bottom
 * line. With "Phone size" the pane is as wide as the screen at that size
 * ([onFit] tells the columns and rows that fit); without, it keeps the
 * computer's width and is wider than the screen.
 * The program's cursor is a honey block where typing shows; at the bottom
 * line the view moves sideways to keep it on screen.
 * At the bottom line the pane's screen begins at the top, as in a terminal: after Ctrl-L the prompt on an
 * empty screen, the old text above it in the history, read by dragging down.
 * A drag past the text's top or bottom turns [onWheel] (notches, positive
 * up), one notch per line: a full screen agent scrolls its own transcript,
 * which the text does not hold. New text does not move the lines being
 * read; at the bottom line the view follows it.
 * Laid out once per text, at one size, and drawn on one canvas, every char
 * in the column the terminal gives it ([PaneColumns]): emoji and glyphs from
 * a phone's own fonts too. Zooming and moving only redraw.
 */
@Composable
fun PaneText(
    shown: PaneShown,
    view: PaneView,
    onFit: (PaneFit) -> Unit,
    onWheel: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val (text, cursor) = shown
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val cell = remember(measurer) { measurer.cell() }
    val columns = rememberPaneColumns(measurer, cell)
    // The rows the phone shows at the readable size: the pane's screen from its top line on fills them.
    var rows by remember { mutableIntStateOf(0) }
    val onScreen = remember(shown, rows) { shown.onScreen(rows) }
    val pane = remember(onScreen, shown.spans, shown.cells) { columns.layout(onScreen, shown.spans, shown.cells) }
    val layout = pane.text
    val current by rememberUpdatedState(layout)
    val reportFit by rememberUpdatedState(onFit)
    val wheel by rememberUpdatedState(onWheel)
    val notches = remember(view) { Notches { cell.height * view.zoom } }
    val lines = remember(onScreen) { onScreen.lines() }
    val seen = remember { Seen(lines) }
    val block = remember(pane, cursor, cell) { cursor?.let { pane.block(it, cell) } }
    val shownBlock by rememberUpdatedState(block)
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
        seen.reveal(block, view, layout.size.toSize())
    }
    Canvas(
        modifier
            .clipToBounds()
            .onSizeChanged {
                seen.viewport = it.toSize()
                val fit = phoneFit(it.toSize(), cell)
                rows = fit.rows.toInt()
                reportFit(fit)
                seen.reveal(shownBlock, view, current.size.toSize())
            }.semantics { this.text = AnnotatedString(text) }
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
            scale(view.zoom, Offset.Zero) {
                pane.draw(this, -top / view.zoom, (size.height - top) / view.zoom)
                block?.let { drawBlock(it, pane) }
            }
        }
    }
}

/**
 * The lines last drawn and the size they were drawn in, to keep the place in
 * them; the cursor's block the view last moved to.
 */
private class Seen(
    var lines: List<String>,
) {
    var viewport = Size.Zero
    private var revealed: Rect? = null

    /**
     * Moves [view] to the cursor's [block] in text of [content] pixels: once
     * per place of the cursor, and once the screen's size is known.
     */
    fun reveal(
        block: Rect?,
        view: PaneView,
        content: Size,
    ) {
        if (block == revealed || viewport.width <= 0f) return
        revealed = block
        block?.let { view.reveal(it.left, it.right, content, viewport) }
    }
}

/** The cursor's [block]: honey, the character under it in the background's colour. */
private fun DrawScope.drawBlock(
    block: Rect,
    pane: PaneLayout,
) {
    drawRect(Honey.accent, block.topLeft, block.size)
    clipRect(block.left, block.top, block.right, block.bottom) {
        pane.draw(this, block.top, block.bottom, Honey.background)
    }
}

/**
 * The [cursor]'s block in this layout, one [cell] wide on its line: past the
 * line's text by its blanks. `null` if it lies outside the text.
 */
private fun PaneLayout.block(
    cursor: PaneCursor,
    cell: Size,
): Rect? = text.block(laidOut(cursor.offset.toInt()), cursor.past.toInt(), cell)

/** The block at [offset] and [past] blanks further, as [PaneLayout.block]. */
private fun TextLayoutResult.block(
    offset: Int,
    past: Int,
    cell: Size,
): Rect? {
    if (offset > layoutInput.text.length) return null
    val line = getLineForOffset(offset)
    val left = getHorizontalPosition(offset, usePrimaryDirection = true) + past * cell.width
    return Rect(left, getLineTop(line), left + cell.width, getLineBottom(line))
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

internal val STYLE =
    TextStyle(
        fontFamily = TerminalFont,
        fontSize = LAID_OUT_AT.sp,
        lineHeight = LINE_HEIGHT.em,
        color = Honey.text,
    )

/** The pane's [PaneColumns] in [STYLE], cells of [cell], kept while they stay. */
@Composable
private fun rememberPaneColumns(
    measurer: TextMeasurer,
    cell: Size,
): PaneColumns {
    val fonts = LocalFontFamilyResolver.current
    return remember(measurer, cell, fonts) {
        PaneColumns(measurer, STYLE, cell, PaneSeparators(fonts.resolve(SymbolsFont).value as Typeface))
    }
}
