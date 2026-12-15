package dev.imkr.app.pane

import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.asComposePath

/**
 * Powerline's separators (U+E0B0 to U+E0D7: arrows, half circles, slants,
 * flames) as a terminal draws them: filling their cell, as wide and as tall
 * as the line, so they join the coloured segments around them. In
 * [typeface] (Symbols Nerd Font Mono) they are squeezed to fit its width and
 * only as tall as its font size; drawn as text at a cell's width they stood
 * low and short beside the segments. Powerline's icons before them (U+E0A0
 * to U+E0A3: branch, line number, padlock) are icons, drawn as text.
 */
class PaneSeparators(
    private val typeface: Typeface,
) {
    private val outlines = HashMap<Int, Path>()

    /** [codePoint]'s outline, its ink stretched to the square 0..1: drawn scaled to a cell. */
    fun outline(codePoint: Int): Path =
        outlines.getOrPut(codePoint) {
            val paint = Paint().apply { typeface = this@PaneSeparators.typeface }
            paint.textSize = OUTLINE_SIZE
            val char = String(Character.toChars(codePoint))
            val path = android.graphics.Path()
            paint.getTextPath(char, 0, char.length, 0f, 0f, path)
            val ink = RectF()
            path.computeBounds(ink, true)
            if (!ink.isEmpty) path.transform(Matrix().apply { setRectToRect(ink, UNIT, Matrix.ScaleToFit.FILL) })
            path.asComposePath()
        }

    companion object {
        /** Whether [codePoint] is a Powerline separator. */
        fun separates(codePoint: Int) = codePoint in FIRST..LAST

        private const val FIRST = 0xE0B0
        private const val LAST = 0xE0D7

        /** The size outlines are taken at, in pixels: large enough that their curves stay smooth when scaled. */
        private const val OUTLINE_SIZE = 1000f

        private val UNIT = RectF(0f, 0f, 1f, 1f)
    }
}
