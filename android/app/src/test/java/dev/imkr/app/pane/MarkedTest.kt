package dev.imkr.app.pane

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkedTest {
    /** The word at [at] in [text], in a pane [width] columns wide. */
    private fun word(
        text: String,
        at: String,
        width: Int = PANE,
    ): String {
        val marked = Marked.wordAt(text, text.indexOf(at), width)
        return text.substring(marked.start, marked.end)
    }

    @Test
    fun `a long press takes the run without blanks, a path or an address whole`() {
        val text = "cat /home/me/notes.txt https://imkr.dev/a?b=c\nnext"
        assertEquals("/home/me/notes.txt", word(text, "me/"))
        assertEquals("https://imkr.dev/a?b=c", word(text, "dev"))
        assertEquals("cat", word(text, "cat"))
    }

    @Test
    fun `a word ends at its line, blanks too`() {
        val text = "end\nstart  \nnext"
        assertEquals("end", word(text, "nd"))
        assertEquals("start", word(text, "start"))
        // Between words: the blanks, not the line break or the next line.
        val blanks = Marked.wordAt(text, text.indexOf("  ") + 1, PANE)
        assertEquals("  ", text.substring(blanks.start, blanks.end))
    }

    @Test
    fun `either end may come first`() {
        val marked = Marked(anchor = 7, focus = 2)
        assertEquals(2, marked.start)
        assertEquals(7, marked.end)
    }

    @Test
    fun `copied lines lose the blanks at their end, the lines stay`() {
        val text = listOf("first   ", "  second  ", "", "third").joinToString("\n")
        assertEquals(listOf("first", "  second", "", "third").joinToString("\n"), copied(text, Marked.all(text)))
        assertEquals(listOf("rst", "  sec").joinToString("\n"), copied(text, Marked(2, text.indexOf("ond"))))
    }

    @Test
    fun `offsets past the text, the blank lines under it on screen, are its end`() {
        val text = "only line  "
        assertEquals("only line", copied(text, Marked(0, text.length + 5)))
        assertEquals("", copied(text, Marked(text.length + 3, text.length + 5)))
    }

    /** As Claude Code broke a long link in a pane 60 columns wide (measured): itself, the lines after indented. */
    private val claude =
        listOf(
            "\u23FA Here it is (see https://github.com/peppermint-digital/imkr",
            "  /blob/main/android/app/src/main/java/dev/imkr/app/pane/Pan",
            "  eText.kt?probe=wrapped-link-0123456789abcdefghij-end).",
            "",
            "\u2500".repeat(60),
        ).joinToString("\n")

    private val link =
        "https://github.com/peppermint-digital/imkr/blob/main/android/app/src/main/java/dev/imkr/app/pane/" +
            "PaneText.kt?probe=wrapped-link-0123456789abcdefghij-end"

    @Test
    fun `a link broken over full lines is marked whole from any of its lines, copied as one`() {
        for (on in listOf("github", "android/app", "wrapped-link")) {
            val marked = Marked.wordAt(claude, claude.indexOf(on), CLAUDE_PANE)
            assertEquals(on, link, copied(claude, marked))
        }
    }

    @Test
    fun `a word does not go on past a line that is not full`() {
        // The line before the link is not full: "(see" stays a word of its own.
        val text = "a short line ending in see\nhttps://imkr.dev/x\n" + "-".repeat(40)
        assertEquals("see", word(text, "see"))
        assertEquals("https://imkr.dev/x", word(text, "https"))
    }

    @Test
    fun `the full line is counted in columns, wide chars two`() {
        // Two CJK chars make the first line as wide as the rule below it: full.
        val text = "\u4E2D\u6587https://imkr.dev/\n  more\n" + "-".repeat(RULE)
        val columns = { from: Int, to: Int -> to - from + (from until to).count { text[it].code > CJK } }
        val marked = Marked.wordAt(text, text.indexOf("more"), RULE, columns)
        assertEquals("\u4E2D\u6587https://imkr.dev/more", copied(text, marked))
        assertEquals("not full counted in chars", "more", copied(text, Marked.wordAt(text, text.indexOf("more"), RULE)))
    }

    @Test
    fun `brackets, quotes and a full stop around a link are not of it, brackets within it are`() {
        assertEquals("https://imkr.dev/a", word("see (https://imkr.dev/a).", "https"))
        assertEquals("https://imkr.dev/a", word("open \"https://imkr.dev/a\", then", "https"))
        assertEquals("https://imkr.dev/a", word("<https://imkr.dev/a>", "https"))
        val wiki = "https://en.wikipedia.org/wiki/Rust_(language)"
        assertEquals(wiki, word("$wiki,", "https"))
        assertEquals("https://imkr.dev/?q=a", word("[https://imkr.dev/?q=a]", "https"))
    }

    @Test
    fun `a handle moved, the marking is its lines as they are`() {
        val marked = Marked.wordAt(claude, claude.indexOf("github"), CLAUDE_PANE)
        val moved = MarkEnd.Focus.moved(marked, marked.end)
        val lines = copied(claude, moved)
        assertTrue(lines, lines.startsWith(link.substring(0, 42) + "\n  /blob"))
    }

    /**
     * In a few short lines the longest is the widest, yet not full: the
     * pane is wider. A word at its end stays a word of its own.
     */
    @Test
    fun `a line is full at the pane's width, not just the widest`() {
        val text = listOf("/home/me/notes.txt", "next").joinToString("\n")
        assertEquals("/home/me/notes.txt", word(text, "/home"))
        val full = Marked.wordAt(text, 0, width = 18)
        assertEquals("exactly the pane's width", "/home/me/notes.txtnext", copied(text, full))
    }
}

/** Where CJK begins: those chars are two columns wide. */
private const val CJK = 0x2E80

/** A pane's columns at the phone's size, wider than these texts. */
private const val PANE = 80

/** The pane Claude's link was measured in. */
private const val CLAUDE_PANE = 60

/** The columns of the rule under a text: as wide as its full line. */
private const val RULE = 21
