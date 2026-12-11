package dev.imkr.app.notify

import dev.imkr.app.core.Answer
import dev.imkr.app.core.Core
import dev.imkr.app.core.asking
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import uniffi.imkr_mobile.Notice

/**
 * The text of the keeper's question [notice] names, read from the machine
 * over the stored pairing's connection (blocking: not on the main thread).
 * `null` when it cannot be read or is no longer open: the notification then
 * names the question by its number.
 */
fun askedText(
    core: Core,
    pairing: PairingStore,
    notice: Notice,
): String? {
    val number = notice.question
    val paired = (pairing.load() as? Stored.Found)?.paired
    if (number == null || paired == null) return null
    val board = core.connect(paired).use { client -> asking { client.questions(notice.host, notice.session) } }
    return (board as? Answer.Ok)
        ?.value
        ?.open
        ?.firstOrNull { it.id == number }
        ?.text
}
