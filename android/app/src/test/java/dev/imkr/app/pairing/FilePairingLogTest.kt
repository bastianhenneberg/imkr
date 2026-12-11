package dev.imkr.app.pairing

import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime

class FilePairingLogTest {
    @get:Rule val folder = TemporaryFolder()

    private val at: Instant = ZonedDateTime.of(2026, 12, 11, 15, 35, 58, 0, ZoneId.systemDefault()).toInstant()

    private fun log() = FilePairingLog(folder.root.resolve("pairing-log"), "0.21.161") { at }

    @Test
    fun `lines carry the time and the version, and outlive the process`() {
        log().note("unreadable by main: javax.crypto.AEADBadTagException: null")
        assertEquals(
            "2026-12-11 15:35:58.000 0.21.161 unreadable by main: javax.crypto.AEADBadTagException: null",
            log().text(),
        )
    }

    @Test
    fun `only the last lines are kept, each on one line`() {
        val log = log()
        repeat(70) { log.note("read $it\nsecond line") }
        val lines = log.text().lines()
        assertEquals(60, lines.size)
        assertEquals("2026-12-11 15:35:58.000 0.21.161 read 69 second line", lines.last())
    }

    @Test
    fun `the same event again is noted once`() {
        // Reading on: the screen and the live service fail the same way, again and again.
        val log = log()
        repeat(3) { log.note("unreadable: no key") }
        log.note("read again by imkr-live")
        log.note("unreadable: no key")
        assertEquals(
            listOf("unreadable: no key", "read again by imkr-live", "unreadable: no key"),
            log.text().lines().map { it.substringAfter("0.21.161 ") },
        )
    }

    @Test
    fun `nothing noted reads as empty`() {
        assertEquals("", log().text())
    }
}
