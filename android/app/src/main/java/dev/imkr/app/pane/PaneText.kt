package dev.imkr.app.pane

import android.graphics.Typeface
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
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
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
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
 * A tap on a link ([PaneShown.links]) offers to open or copy it ([PaneLinks]); a long press marks text.
 */
@Composable
fun PaneText(
    shown: PaneShown,
    view: PaneView,
    onFit: (PaneFit) -> Unit,
    onWheel: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    // While text is marked, the text it is marked in stays: new output would move it under the handles.
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val cell = remember(measurer) { measurer.cell() }
    val marker = rememberPaneMarker(view, cell)
    val drawn = marker.marking?.shown ?: shown
    val (text, cursor) = drawn
    val columns = rememberPaneColumns(measurer, cell)
    // The rows the phone shows at the readable size: the pane's screen from its top line on fills them.
    var rows by remember { mutableIntStateOf(0) }
    val onScreen = remember(drawn, rows) { drawn.onScreen(rows) }
    val pane = remember(onScreen, drawn.spans, drawn.cells) { columns.layout(onScreen, drawn.spans, drawn.cells) }
    val layout = pane.text
    val current by rememberUpdatedState(pane)
    val latest by rememberUpdatedState(shown)
    val screenText by rememberUpdatedState(onScreen)
    val reportFit by rememberUpdatedState(onFit)
    val wheel by rememberUpdatedState(onWheel)
    val notches = remember(view) { Notches { cell.height * view.zoom } }
    val lines = remember(onScreen) { onScreen.lines() }
    val seen = remember { Seen(lines) }
    val block = remember(pane, cursor, cell) { cursor?.let { pane.block(it, cell) } }
    val shownBlock by rememberUpdatedState(block)
    val marks = remember(pane, marker.marking) { marker.marking?.let { pane.marks(it.marked) } }
    val links = remember { PaneLinks() }
    // Before this text is drawn: the lines being read stay where they are.
    SideEffect { seen.drawing(lines, block, view, cell.height, layout.size.toSize()) }
    marker.Menu(pane, seen)
    Box(
        modifier
            .clipToBounds()
            .onGloballyPositioned { seen.coordinates = it }
            .onSizeChanged {
                seen.viewport = it.toSize()
                val fit = phoneFit(it.toSize(), cell)
                rows = fit.rows.toInt()
                reportFit(fit)
                seen.reveal(shownBlock, view, current.text.size.toSize())
            },
    ) {
        Canvas(
            Modifier
                .fillMaxSize()
                .semantics { this.text = AnnotatedString(text) }
                .gestures(
                    view,
                    { current.text.size.toSize() },
                    // Marked, the text stands still: the program's own scrolling would not show.
                    onWheel = { past -> notches.take(past).takeIf { it != 0 && marker.marking == null }?.let(wheel) },
                    onLongPress = { at, viewport -> marker.markWord(at, current, screenText, latest, viewport) },
                    // Marked, a tap ends it; else one on a link offers it (the text drawn is the latest).
                    onTap = { at, viewport ->
                        if (marker.marking != null) {
                            marker.end()
                        } else {
                            links.tap(at, current, view, viewport, latest.links)
                        }
                    },
                ),
        ) { drawPane(pane, view, marks, block) }
        marker.Handles(pane, seen, cell.height)
        links.Menu()
    }
}

/**
 * [pane] as [view] shows it, its [marks] behind it, the cursor's [block] over it: honey, the character under
 * it in the background's colour.
 */
private fun DrawScope.drawPane(
    pane: PaneLayout,
    view: PaneView,
    marks: Path?,
    block: Rect?,
) {
    val layout = pane.text
    val top = textTop(layout.size.height.toFloat(), view, size.height)
    translate(-view.x, top) {
        scale(view.zoom, Offset.Zero) {
            marks?.let { drawPath(it, MARKED) }
            pane.draw(this, -top / view.zoom, (size.height - top) / view.zoom)
            block?.let {
                drawRect(Honey.accent, it.topLeft, it.size)
                clipRect(it.left, it.top, it.right, it.bottom) { pane.draw(this, it.top, it.bottom, Honey.background) }
            }
        }
    }
}

/**
 * What fingers do on the text of [view], [content] pixels at the readable
 * size: a drag moves it, a pinch zooms, a double tap goes to the overview
 * and back; a drag past its top or bottom goes to [onWheel] (pixels on
 * screen), a long press to [onLongPress] (where, on a screen of what size),
 * a tap to [onTap] (where, on a screen of what size).
 */
private fun Modifier.gestures(
    view: PaneView,
    content: () -> Size,
    onWheel: (Float) -> Unit,
    onLongPress: (Offset, Size) -> Unit,
    onTap: (Offset, Size) -> Unit,
): Modifier =
    pointerInput(view) {
        detectTransformGestures { centroid, pan, zoomBy, _ ->
            onWheel(view.transform(centroid, pan, zoomBy, content(), size.toSize()))
        }
    }.pointerInput(view) {
        detectTapGestures(
            onDoubleTap = { view.toggle(content(), size.toSize()) },
            onLongPress = { onLongPress(it, size.toSize()) },
            onTap = { onTap(it, size.toSize()) },
        )
    }

/** The text marked ([marked]) and the text it is marked in ([shown]), held while it is. */
@Immutable
data class Marking(
    val shown: PaneShown,
    val marked: Marked,
)

/**
 * Where the top of text [height] pixels high (at the readable size) is on
 * a screen [viewport] pixels high, shown as [view] says: text that fits
 * starts at the top, as in a terminal; taller text ends at the bottom.
 */
internal fun textTop(
    height: Float,
    view: PaneView,
    viewport: Float,
): Float {
    val shown = height * view.zoom
    return if (shown <= viewport) 0f else viewport - shown + view.up
}

/** The offset in the pane's text ([onScreen]) under [point] on a screen of [viewport], shown as [view] says. */
internal fun PaneLayout.offsetAt(
    point: Offset,
    view: PaneView,
    viewport: Size,
): Int {
    val top = textTop(text.size.height.toFloat(), view, viewport.height)
    val at = Offset((point.x + view.x) / view.zoom, (point.y - top) / view.zoom)
    return inText(text.getOffsetForPosition(at))
}

/** Where [offset] in the pane's text is on a screen of [viewport], shown as [view] says: at its line's bottom. */
internal fun PaneLayout.onScreenAt(
    offset: Int,
    view: PaneView,
    viewport: Size,
): Offset {
    val laidOut = laidOut(offset).coerceIn(0, text.layoutInput.text.length)
    val line = text.getLineForOffset(laidOut)
    val top = textTop(text.size.height.toFloat(), view, viewport.height)
    val x = text.getHorizontalPosition(laidOut, usePrimaryDirection = true)
    return Offset(x * view.zoom - view.x, text.getLineBottom(line) * view.zoom + top)
}

/** The outline of [marked] in the laid out text: what is drawn behind it. */
private fun PaneLayout.marks(marked: Marked): Path {
    val end = text.layoutInput.text.length
    return text.getPathForRange(laidOut(marked.start).coerceIn(0, end), laidOut(marked.end).coerceIn(0, end))
}

/** Behind marked text: the honey of the cursor, the text still readable through it. */
private val MARKED = Honey.accent.copy(alpha = 0.4f)

/**
 * The lines last drawn and the size they were drawn in, to keep the place in
 * them; the cursor's block the view last moved to.
 */
internal class Seen(
    var lines: List<String>,
) {
    var viewport = Size.Zero

    /** Where the pane is in the window: the menu of marked text is placed by it. */
    var coordinates: LayoutCoordinates? = null
    private var revealed: Rect? = null

    /**
     * [lines] with the cursor's [block] are drawn next, in text of [content]
     * pixels, lines [line] pixels high: the lines being read stay where they
     * are in [view], at the bottom line it follows new ones and the cursor.
     */
    fun drawing(
        lines: List<String>,
        block: Rect?,
        view: PaneView,
        line: Float,
        content: Size,
    ) {
        if (this.lines !== lines) {
            val fromBottom = (view.up / (line * view.zoom)).toInt()
            linesAdded(this.lines, lines, fromBottom, READ_WINDOW)?.let {
                view.follow(it, line, content, viewport)
            }
            this.lines = lines
        }
        reveal(block, view, content)
    }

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
