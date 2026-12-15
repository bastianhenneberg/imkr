package dev.imkr.app.pane

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.isSpecified
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import dev.imkr.app.ui.withSymbols
import uniffi.imkr_mobile.PaneCells
import uniffi.imkr_mobile.PaneSpan
import kotlin.math.abs

/**
 * A pane's text laid out with every char in the column the terminal gives it.
 * Almost every char is one column and, in [TerminalFont] or as a [PaneIcon],
 * one cell wide: those are laid out as they are, at once. The others stand
 * in the layout as blanks, as many as their columns (a blank is exactly one
 * cell), and their glyphs are drawn over them: the cells the machine counts
 * other than one char one column ([PaneCells]: emoji, CJK, a char with
 * U+FE0F or an accent over it), and chars no bundled font has, which a
 * phone's own fonts draw at widths of their own (☸ about 1.7 cells). A
 * glyph wider than its columns is drawn smaller, one narrower centred.
 */
class PaneColumns(
    private val measurer: TextMeasurer,
    private val style: TextStyle,
    private val cell: Size,
    private val separators: PaneSeparators,
) {
    /** Whether a code point outside ASCII is one cell wide as the pane draws it: measured once each. */
    private val oneCell = HashMap<Int, Boolean>()

    /** The glyphs drawn over their blanks, by text and looks. */
    private val glyphs = HashMap<AnnotatedString, TextLayoutResult>()

    /** [text] in its looks ([spans]) laid out in its columns, [cells] its cells that are not one char one column. */
    fun layout(
        text: String,
        spans: List<PaneSpan>,
        cells: List<PaneCells>,
    ): PaneLayout {
        val places = places(text, cells)
        if (places.isEmpty()) {
            return PaneLayout(laidOut(text, spans), places, cell.width)
        }
        val laidOut = StringBuilder(text.length)
        var at = 0
        for (place in places) {
            laidOut.append(text, at, place.start).append(" ".repeat(place.columns))
            at = place.end
        }
        laidOut.append(text, at, text.length)
        val shifted =
            spans.map { span ->
                span.copy(
                    start = shift(places, span.start.toInt()).toUInt(),
                    end = shift(places, span.end.toInt()).toUInt(),
                )
            }
        if (glyphs.size > MAX_GLYPHS) glyphs.clear()
        for (place in places) {
            val drawn = text.substring(place.start, place.end)
            val codePoint = drawn.codePointAt(0)
            if (drawn.length == 1 && PaneSeparators.separates(codePoint)) {
                place.outline = separators.outline(codePoint)
                place.color = looksAt(spans, place.start)?.color?.let { Color(it.toInt()) } ?: style.color
                continue
            }
            // The blanks under it carry its background: the glyph's own would be the height of its line.
            val span = looksAt(spans, place.start)?.copy(start = 0u, end = drawn.length.toUInt(), background = null)
            val looks = paneText(drawn, listOfNotNull(span))
            place.glyph = glyphs.getOrPut(looks) { measurer.measure(looks, style, softWrap = false) }
        }
        return PaneLayout(laidOut(laidOut.toString(), shifted), places, cell.width)
    }

    private fun laidOut(
        text: String,
        spans: List<PaneSpan>,
    ) = measurer.measure(paneText(text, spans), style, softWrap = false)

    /**
     * The places in [text], in order: [cells], and the chars that are not one
     * cell wide as one column; each with its line and column.
     */
    private fun places(
        text: String,
        cells: List<PaneCells>,
    ): List<Place> {
        val places = ArrayList<Place>()
        var next = 0
        var line = 0
        var column = 0
        // How much longer the laid out text is than the text, up to here.
        var longer = 0
        var at = 0
        while (at < text.length) {
            while (next < cells.size && cells[next].start.toInt() < at) next++
            val given = cells.getOrNull(next)?.takeIf { it.start.toInt() == at && it.end.toInt() <= text.length }
            val char = text[at]
            val end: Int
            var columns = NONE
            when {
                given != null -> {
                    next++
                    end = given.end.toInt()
                    columns = given.columns.toInt()
                }

                char == '\n' -> {
                    end = at + 1
                    line++
                    column = 0
                }

                char.code < ASCII_END -> {
                    end = at + 1
                    column++
                }

                else -> {
                    val codePoint = text.codePointAt(at)
                    end = at + Character.charCount(codePoint)
                    if (fitsOneCell(codePoint)) column++ else columns = 1
                }
            }
            if (columns != NONE) {
                places += Place(at, end, columns, at + longer, line, column)
                longer += columns - (end - at)
                column += columns
            }
            at = end
        }
        return places
    }

    /** Whether [codePoint] is drawn as text, one cell wide: not a separator, measured once. */
    private fun fitsOneCell(codePoint: Int) =
        !PaneSeparators.separates(codePoint) && oneCell.getOrPut(codePoint) { measuresOneCell(codePoint) }

    private fun measuresOneCell(codePoint: Int): Boolean {
        val char = String(Character.toChars(codePoint))
        val width = measurer.measure(withSymbols(char, PaneIcon), style, softWrap = false).getLineRight(0)
        return abs(width - cell.width) <= cell.width * SLACK
    }

    private companion object {
        /** No place: the char is laid out as it is. */
        const val NONE = -1

        /** The first code point past ASCII: below it, every char is a cell in [TerminalFont]. */
        const val ASCII_END = 0x80

        /** How far a glyph may be off a cell's width and still count as one: rounding, not a font's own width. */
        const val SLACK = 0.02f

        /** The glyphs kept: more than a screen of different ones is rare. */
        const val MAX_GLYPHS = 512
    }
}

/**
 * A place for a glyph: [start] to [end] in the text, [columns] wide, at
 * [laidOut] in the laid out text, on [line] from [column] on; [glyph] is
 * what is drawn there.
 */
class Place internal constructor(
    val start: Int,
    val end: Int,
    val columns: Int,
    val laidOut: Int,
    val line: Int,
    val column: Int,
) {
    internal var glyph: TextLayoutResult? = null

    /** A Powerline separator's outline in the square 0..1, filled to the cell in [color]. */
    internal var outline: Path? = null
    internal var color: Color = Color.Unspecified
}

/** [offset] in the text as an offset in its laid out text, [places] in order: one inside a place is the place's. */
private fun shift(
    places: List<Place>,
    offset: Int,
): Int {
    val before = -places.binarySearch { if (it.start <= offset) -1 else 1 } - 2
    val place = places.getOrNull(before) ?: return offset
    return if (offset < place.end) place.laidOut else offset - place.end + place.laidOut + place.columns
}

/** The span of [spans] (in order, not overlapping) that [offset] lies in. */
private fun looksAt(
    spans: List<PaneSpan>,
    offset: Int,
): PaneSpan? {
    val before = -spans.binarySearch { if (it.start.toInt() <= offset) -1 else 1 } - 2
    return spans.getOrNull(before)?.takeIf { offset < it.end.toInt() }
}

/**
 * A pane's text laid out ([text]), with the [places] whose glyphs are drawn
 * over its blanks, cells [cellWidth] pixels wide.
 */
class PaneLayout internal constructor(
    val text: TextLayoutResult,
    val places: List<Place>,
    private val cellWidth: Float,
) {
    /** [offset] in the pane's text as an offset in [text]. */
    fun laidOut(offset: Int) = shift(places, offset)

    /**
     * [offset] in [text] as an offset in the pane's text: one among a
     * place's blanks is the edge of its glyph nearer to it, never inside it.
     */
    fun inText(offset: Int): Int {
        val before = -places.binarySearch { if (it.laidOut <= offset) -1 else 1 } - 2
        val place = places.getOrNull(before) ?: return offset
        val into = offset - place.laidOut
        return when {
            into >= place.columns -> place.end + into - place.columns
            into * 2 < place.columns -> place.start
            else -> place.end
        }
    }

    /**
     * Draws it, the glyphs only of the places on lines from [top] to [bottom]
     * (its pixels, what is seen of it): [color] instead of the text's own
     * colours, if specified.
     */
    fun draw(
        scope: DrawScope,
        top: Float,
        bottom: Float,
        color: Color = Color.Unspecified,
    ) {
        scope.drawText(text, color)
        if (places.isEmpty()) return
        val first = text.getLineForVerticalPosition(top)
        val last = text.getLineForVerticalPosition(bottom)
        val from = -places.binarySearch { if (it.line < first) -1 else 1 } - 1
        val seen = places.subList(from, places.size).asSequence().takeWhile { it.line <= last }
        for (place in seen) {
            place.outline?.let { outline ->
                val lineTop = text.getLineTop(place.line)
                scope.translate(place.column * cellWidth, lineTop) {
                    scale(place.columns * cellWidth, text.getLineBottom(place.line) - lineTop, Offset.Zero) {
                        drawPath(outline, if (color.isSpecified) color else place.color)
                    }
                }
            }
            val glyph = place.glyph ?: continue
            val room = place.columns * cellWidth
            val width = glyph.getLineRight(0)
            val by = if (width > room) room / width else 1f
            val left = place.column * cellWidth + (room - width * by) / 2
            scope.translate(left, text.getLineBaseline(place.line) - glyph.firstBaseline * by) {
                scale(by, Offset.Zero) { drawText(glyph, color) }
            }
        }
    }
}
