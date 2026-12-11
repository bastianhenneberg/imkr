package dev.imkr.app.pairing

import java.io.File
import java.io.IOException
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/**
 * What happened to the stored pairing, line by line, for the person to copy
 * when the app cannot read it: why a read failed, when a key was made, when
 * it was read again. Holds
 * no secret — no token, no code, no address.
 */
interface PairingLog {
    fun note(event: String)

    /** All lines, oldest first; empty when nothing was noted. */
    fun text(): String
}

/** A [PairingLog] in [file], the last [LINES] lines, each with the time and the app's [version]. */
class FilePairingLog(
    private val file: File,
    private val version: String,
    private val now: () -> Instant = Instant::now,
) : PairingLog {
    /** The last event noted: the same again, every read on of a pairing still unreadable, is not noted. */
    private var last: String? = null

    @Synchronized
    override fun note(event: String) {
        val flat = event.replace('\n', ' ')
        if (flat == last) return
        last = flat
        val line = "${STAMP.format(now())} $version $flat"
        try {
            val kept = (lines() + line).takeLast(LINES)
            file.writeText(kept.joinToString("\n", postfix = "\n"))
        } catch (_: IOException) {
            // The log only explains; a full disk must not break reading the pairing.
        }
    }

    @Synchronized
    override fun text(): String = lines().joinToString("\n")

    private fun lines(): List<String> =
        try {
            if (file.exists()) file.readLines().filter(String::isNotEmpty) else emptyList()
        } catch (_: IOException) {
            emptyList()
        }

    private companion object {
        const val LINES = 60
        val STAMP: DateTimeFormatter =
            DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss.SSS").withZone(ZoneId.systemDefault())
    }
}
