package dev.imkr.app.pane

import androidx.compose.ui.text.AnnotatedString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class PaneShownTest {
    private fun shown(
        lines: Int,
        screenTop: Int?,
    ) = PaneShown(AnnotatedString(List(lines) { "line $it" }.joinToString("\n")), screenTop = screenTop)

    @Test
    fun `the screen from its top line on fills the phone's rows`() {
        // Ctrl-L: ten lines of history, the prompt the screen's only row.
        val padded = shown(11, screenTop = 10).onScreen(rows = 5)
        assertEquals(15, padded.text.lines().size)
        assertEquals("line 10", padded.text.lines()[10])
        assertEquals(listOf("", "", "", ""), padded.text.lines().drop(11))
    }

    @Test
    fun `a full screen, or none said, stays as it is`() {
        val full = shown(15, screenTop = 10)
        assertSame(full.text, full.onScreen(rows = 5))
        val older = shown(11, screenTop = null)
        assertSame(older.text, older.onScreen(rows = 5))
    }
}
