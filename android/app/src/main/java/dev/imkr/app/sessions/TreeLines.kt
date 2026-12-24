package dev.imkr.app.sessions

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import dev.imkr.app.ui.Honey

/** The list's edge: a machine's heading starts there. */
internal val EDGE = 12.dp

/**
 * The tree's columns, measured from the list's monospace character [char]
 * so the lines fit at any font size. A column is one and a half characters:
 * flat, as the sidebar is, with room for a branch. Column 0 runs under a
 * machine's ▾; a row's first character stands over its children's column.
 * [answers]: keepers have the button for their answers behind their name.
 */
@Immutable
internal class TreeLook(
    val char: Dp,
    val answers: Boolean = true,
) {
    private val column = char * 1.5f

    fun centre(i: Int): Dp = EDGE + char / 2 + column * i

    /** Where a text row with [lines] starts: its first character over the column after its joint. */
    fun textStart(lines: Lines): Dp = centre(if (lines.joint == null) lines.column else lines.column + 1) - char / 2
}

@Composable
internal fun rememberTreeLook(answers: Boolean): TreeLook {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    return remember(measurer, density, answers) {
        val width = measurer.measure("0", Mono).size.width
        TreeLook(with(density) { width.toDp() }, answers)
    }
}

/**
 * How opaque a line is over the background: dimmer than the text it comes
 * from, still 3:1 or more against the background for each colour (muted's
 * is the lowest, 3.2:1). A colour already dimmer, the background's honey,
 * keeps its own (about 3.8:1).
 */
internal const val LINE_ALPHA = 0.7f

/** A line's colour: that of what it comes from, as its row shows it, dimmed. */
internal fun Tint.color(): Color =
    when (this) {
        is Tint.Machine -> if (off) Honey.muted else Honey.cyan
        Tint.Keeper -> Honey.keeper
        Tint.Session -> Honey.text
        is Tint.Window -> Honey.window(number)
        Tint.Closed -> Honey.muted
    }.let { it.copy(alpha = minOf(it.alpha, LINE_ALPHA)) }

/**
 * Draws [lines] behind a row, each in the colour of what it comes from: rails
 * through it, its joint to its parent at [anchor] (the middle of its first
 * line, from the row's height; `null` for the row's middle), stopping [reach]
 * short of its first character, and the start of the line to its children,
 * [drop] under the anchor.
 */
internal fun Modifier.treeLines(
    lines: Lines,
    look: TreeLook,
    anchor: (Density.(height: Float) -> Float)? = null,
    reach: Dp = look.char / 2 + 2.dp,
    drop: Dp = look.char,
): Modifier =
    drawBehind {
        val y = anchor?.invoke(this, size.height) ?: (size.height / 2)
        lines.rails.forEachIndexed { i, tint -> tint?.let { rail(look, it, i, 0f, size.height) } }
        val column = lines.column
        lines.joint?.let { joint ->
            rail(look, joint.to, column, 0f, y)
            joint.next?.let { rail(look, it, column, y, size.height) }
            branch(look, joint.to, column, (look.centre(column + 1) - reach).toPx(), y)
        }
        lines.down?.let {
            rail(look, it, if (lines.joint == null) column else column + 1, y + drop.toPx(), size.height)
        }
    }

/** The x of column [i]'s line: from the left, or from the right in a right-to-left layout. */
private fun DrawScope.x(
    look: TreeLook,
    i: Int,
): Float = look.centre(i).toPx().let { if (layoutDirection == LayoutDirection.Rtl) size.width - it else it }

private fun DrawScope.rail(
    look: TreeLook,
    tint: Tint,
    i: Int,
    from: Float,
    to: Float,
) {
    if (to > from) drawLine(tint.color(), Offset(x(look, i), from), Offset(x(look, i), to), 1.dp.toPx())
}

private fun DrawScope.branch(
    look: TreeLook,
    tint: Tint,
    i: Int,
    end: Float,
    y: Float,
) {
    val from = x(look, i)
    val to = if (layoutDirection == LayoutDirection.Rtl) size.width - end else end
    drawLine(tint.color(), Offset(from, y), Offset(to, y), 1.dp.toPx())
}
