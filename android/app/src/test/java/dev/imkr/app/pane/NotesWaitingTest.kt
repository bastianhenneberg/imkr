package dev.imkr.app.pane

import dev.imkr.app.pane
import dev.imkr.app.session
import org.junit.Assert.assertEquals
import org.junit.Test

class NotesWaitingTest {
    private val site = session("site", pane(0, "zsh", 1, "site"), pane(2, "claude", 1, "site").copy(notes = 3u))

    @Test
    fun `before the notepad is read, the list's count of the pane`() {
        assertEquals(3, notesWaiting(null, site, 2u))
        assertEquals(0, notesWaiting(null, site, 0u))
    }

    @Test
    fun `once read here, the notepad's own count, also after handing one over`() {
        assertEquals(2, notesWaiting(2, site, 2u))
        assertEquals(0, notesWaiting(0, site, 2u))
    }

    @Test
    fun `no session known yet, no number`() = assertEquals(0, notesWaiting(null, null, 2u))
}
