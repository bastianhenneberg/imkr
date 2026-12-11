package dev.imkr.app.settings

import org.junit.Assert.assertEquals
import org.junit.Test

class ShellQuotedTest {
    @Test
    fun `plain names stay as they are`() {
        assertEquals("Pixel-2", shellQuoted("Pixel-2"))
    }

    @Test
    fun `anything else is one single-quoted word`() {
        assertEquals("'Pixel 8'", shellQuoted("Pixel 8"))
        assertEquals("'a\$b \"c\"'", shellQuoted("a\$b \"c\""))
        assertEquals("'Bastian'\\''s phone'", shellQuoted("Bastian's phone"))
        assertEquals("''", shellQuoted(""))
    }
}
