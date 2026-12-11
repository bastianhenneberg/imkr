package dev.imkr.app.notify

import dev.imkr.app.FakeCore
import dev.imkr.app.FakeStore
import dev.imkr.app.NOTICE
import dev.imkr.app.paired
import dev.imkr.app.pairing.Stored
import dev.imkr.app.questions.BOARD
import dev.imkr.app.questions.LONG
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.NoticeKind

class AskedTest {
    private val core = FakeCore().apply { client.board = { BOARD } }
    private val notice = NOTICE.copy(kind = NoticeKind.QUESTION, session = "keeper", question = 3u)

    @Test
    fun `a question's text is read over the stored pairing, and the connection closed`() {
        assertEquals(LONG, askedText(core, FakeStore(Stored.Found(paired())), notice))
        assertEquals(listOf(paired()), core.connected)
        assertTrue(core.client.closed)
    }

    @Test
    fun `no text without a pairing, for a question no longer open, or when the machine fails`() {
        assertNull(askedText(core, FakeStore(), notice))
        val store = FakeStore(Stored.Found(paired()))
        assertNull(askedText(core, store, notice.copy(question = 1u)))
        assertNull(askedText(core, store, notice.copy(question = null)))
        core.client.board = { throw ClientException.Server(404u, "not found") }
        assertNull(askedText(core, store, notice))
    }
}
