package dev.imkr.app.pane

import androidx.compose.runtime.Immutable

/**
 * Text marked in a pane, from [anchor] to [focus]: offsets in the pane's
 * text, each the place between two chars. A handle moves one of them; past
 * the other, the marking runs the other way. [joined] marks one word broken
 * over full lines ([wordAt]): it is copied as one, without the breaks.
 */
@Immutable
data class Marked(
    val anchor: Int,
    val focus: Int,
    val joined: Boolean = false,
) {
    val start get() = minOf(anchor, focus)
    val end get() = maxOf(anchor, focus)

    /** Whether it marks nothing at all. */
    val empty get() = anchor == focus

    companion object {
        /** All of [text]. */
        fun all(text: String) = Marked(0, text.length)

        /**
         * The word in [text] at [offset], as a terminal takes one: the run
         * of chars without a blank, a path or a link whole. A run that ends
         * a full line goes on in the next one after its indent, as a link a
         * program broke over lines does (Claude Code breaks a long link
         * itself, at the pane's width, the lines after it indented). Full is
         * as wide as the widest line and at least [width] columns, the
         * pane's width at the phone's size: [columns] counts the columns
         * from one offset to another. Brackets and quotes around it that do not
         * pair within it, and a full stop or comma after it, are left out.
         * Between words: the blanks around [offset] on its line.
         */
        fun wordAt(
            text: String,
            offset: Int,
            width: Int,
            columns: (Int, Int) -> Int = { from, to -> to - from },
        ): Marked {
            val at = offset.coerceIn(0, text.length)
            if (text.getOrNull(at)?.isWhitespace() != false) {
                val blank = { char: Char -> char != '\n' && char.isWhitespace() }
                var start = at
                while (start > 0 && blank(text[start - 1])) start--
                var end = at
                while (end < text.length && blank(text[end])) end++
                return Marked(start, end)
            }
            val lines = Lines(text, width, columns)
            var start = runStart(text, at)
            var end = runEnd(text, at)
            while (true) {
                val before = lines.continued(start) ?: break
                start = runStart(text, before)
            }
            while (true) {
                val next = lines.continuing(end) ?: break
                end = runEnd(text, next)
            }
            return trimmed(text, start, end)
        }

        private fun runStart(
            text: String,
            at: Int,
        ): Int {
            var start = at
            while (start > 0 && !text[start - 1].isWhitespace()) start--
            return start
        }

        private fun runEnd(
            text: String,
            at: Int,
        ): Int {
            var end = at
            while (end < text.length && !text[end].isWhitespace()) end++
            return end
        }

        /**
         * [start] to [end] in [text] without what surrounds a word in prose:
         * quotes, a full stop or comma after it, brackets around it, and
         * a bracket that does not pair within it.
         */
        private fun trimmed(
            text: String,
            start: Int,
            end: Int,
        ): Marked {
            var from = start
            var to = end

            fun count(char: Char) = (from until to).count { text[it] == char }
            while (to > from) {
                val first = text[from]
                val last = text[to - 1]
                val opener = OPENERS[last]
                val closer = CLOSERS[first]
                when {
                    last in TRAILING || last in QUOTES -> {
                        to--
                    }

                    first in QUOTES -> {
                        from++
                    }

                    closer == last && to - from > 1 -> {
                        from++
                        to--
                    }

                    opener != null && count(last) > count(opener) -> {
                        to--
                    }

                    closer != null && count(first) > count(closer) -> {
                        from++
                    }

                    else -> {
                        break
                    }
                }
            }
            return Marked(from, to, joined = text.indexOf('\n', from) in from until to)
        }

        /** After a word in prose, not of it. */
        private const val TRAILING = ".,;:!?"

        /** Quotes: never of a link or a path. */
        private const val QUOTES = "\"'`"

        /** Brackets by their closer, and by their opener. */
        private val OPENERS = mapOf(')' to '(', ']' to '[', '}' to '{', '>' to '<')
        private val CLOSERS = OPENERS.entries.associate { (close, open) -> open to close }
    }
}

/**
 * The lines of [text], to follow a word over the breaks of full ones, at
 * least [width] columns: [columns] counts the columns from one offset to
 * another.
 */
private class Lines(
    private val text: String,
    private val width: Int,
    private val columns: (Int, Int) -> Int,
) {
    /** The columns of the widest line, its blanks at the end not counted, and at least [width]: a full line's. */
    private val full by lazy {
        var widest = width
        var start = 0
        while (start <= text.length) {
            val end = text.indexOf('\n', start).let { if (it < 0) text.length else it }
            widest = maxOf(widest, columns(start, trimmedEnd(start, end)))
            start = end + 1
        }
        widest
    }

    private fun trimmedEnd(
        start: Int,
        end: Int,
    ): Int {
        var to = end
        while (to > start && text[to - 1].isWhitespace()) to--
        return to
    }

    private fun lineStart(at: Int) = text.lastIndexOf('\n', at - 1) + 1

    private fun lineEnd(at: Int) = text.indexOf('\n', at).let { if (it < 0) text.length else it }

    /**
     * A run ending at [end] that ends a full line: the offset the next line
     * goes on at after its indent, if it does.
     */
    fun continuing(end: Int): Int? {
        val lineEnd = lineEnd(end)
        val endsFullLine =
            lineEnd < text.length && trimmedEnd(end, lineEnd) == end && columns(lineStart(end), end) >= full
        var next = lineEnd + 1
        while (next < text.length && text[next] != '\n' && text[next].isWhitespace()) next++
        return next.takeIf { endsFullLine && it < text.length && !text[it].isWhitespace() }
    }

    /**
     * A run starting at [start] after its line's indent, where the line
     * before is full and ends in a char: that char's offset.
     */
    fun continued(start: Int): Int? {
        val lineStart = lineStart(start)
        if (lineStart == 0 || (lineStart until start).any { !text[it].isWhitespace() }) return null
        val end = trimmedEnd(lineStart(lineStart - 1), lineStart - 1)
        return (end - 1).takeIf { end > 0 && continuing(end) == start }
    }
}

/**
 * What [marked] holds of [text], as it is copied: each line without the
 * blanks at its end, the terminal's empty cells; a [Marked.joined] word as
 * one, without its breaks and indents. Offsets past the text (the blank
 * lines below it on screen) are its end.
 */
fun copied(
    text: String,
    marked: Marked,
): String {
    val start = marked.start.coerceIn(0, text.length)
    val end = marked.end.coerceIn(start, text.length)
    val lines = text.substring(start, end).split('\n')
    return if (marked.joined) lines.joinToString("") { it.trim() } else lines.joinToString("\n") { it.trimEnd() }
}
