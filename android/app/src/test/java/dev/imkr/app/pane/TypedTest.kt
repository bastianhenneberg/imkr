package dev.imkr.app.pane

import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.PaneKey

class TypedTest {
    private fun text(text: String) = Typed.Text(text)

    private fun keys(vararg keys: PaneKey) = Typed.Keys(keys.toList())

    @Test
    fun `a key typed is its text`() {
        assertEquals(listOf(text("l")), typedBetween("", "l"))
        assertEquals(listOf(text("ls -la")), typedBetween("", "ls -la"))
    }

    @Test
    fun `a character taken away is a Backspace each`() {
        assertEquals(listOf(keys(PaneKey.BACKSPACE)), typedBetween(" ", ""))
        assertEquals(listOf(keys(PaneKey.BACKSPACE, PaneKey.BACKSPACE)), typedBetween("ab", ""))
    }

    @Test
    fun `a line break is Enter, in its place`() {
        assertEquals(listOf(keys(PaneKey.ENTER)), typedBetween("", "\n"))
        assertEquals(
            listOf(text("ls"), keys(PaneKey.ENTER), text("pwd"), keys(PaneKey.ENTER)),
            typedBetween("", "ls\npwd\n"),
        )
    }

    /** A keyboard composing a word replaces it with each letter: only the new one goes on. */
    @Test
    fun `a word composed again is not typed twice`() {
        assertEquals(listOf(text("h")), typedBetween("ec", "ech"))
        assertEquals(listOf(keys(PaneKey.BACKSPACE), text("ho")), typedBetween("ecx", "echo"))
    }

    @Test
    fun `runs join neighbours of a kind and keep the order`() {
        val typed =
            listOf(
                text("l"),
                text("s"),
                keys(PaneKey.BACKSPACE),
                keys(PaneKey.BACKSPACE),
                text("pwd"),
                keys(PaneKey.ENTER),
            )
        assertEquals(
            listOf(text("ls"), keys(PaneKey.BACKSPACE, PaneKey.BACKSPACE), text("pwd"), keys(PaneKey.ENTER)),
            inRuns(typed),
        )
    }
}
