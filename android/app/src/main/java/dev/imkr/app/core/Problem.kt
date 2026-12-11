package dev.imkr.app.core

import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.InternalException

/** What went wrong in a call to the machine, for a screen to say. */
sealed interface Problem {
    /** The machine does not know this device (any more). */
    data object NotPaired : Problem

    data class WrongCode(
        val detail: String,
    ) : Problem

    /** The machine refused the phone's name: it is the machine's own. */
    data class NameRefused(
        val detail: String,
    ) : Problem

    data class NotInVpn(
        val host: String,
    ) : Problem

    /** The machine did not show the certificate it was paired with: stop, pair again. */
    data class WrongCertificate(
        val host: String,
    ) : Problem

    data class Unreachable(
        val host: String,
        val port: Int,
        val reason: String,
    ) : Problem

    data class Server(
        val status: Int,
        val detail: String,
    ) : Problem

    /** A recording to dictate that the core would not send: too long, empty. */
    data class Recording(
        val detail: String,
    ) : Problem

    /** The imkr on the machine is older than what was asked of it: nothing changed. */
    data object TooOld : Problem

    /** The core failed (a Rust panic): a bug in imkr, not in the network. */
    data class Internal(
        val detail: String,
    ) : Problem
}

/** What a call into the core gave: its value, or the [Problem] it raised. */
sealed interface Answer<out T> {
    data class Ok<out T>(
        val value: T,
    ) : Answer<T>

    data class Err(
        val problem: Problem,
    ) : Answer<Nothing>
}

/**
 * Runs [call], a call into the core. Only the core's own errors are caught:
 * anything else is a bug in the app and stays a crash.
 */
inline fun <T> asking(call: () -> T): Answer<T> =
    try {
        Answer.Ok(call())
    } catch (e: ClientException) {
        Answer.Err(e.toProblem())
    } catch (e: InternalException) {
        Answer.Err(Problem.Internal(e.message.orEmpty()))
    }

fun ClientException.toProblem(): Problem =
    when (this) {
        is ClientException.NotPaired -> Problem.NotPaired
        is ClientException.WrongCode -> Problem.WrongCode(detail)
        is ClientException.NameRefused -> Problem.NameRefused(detail)
        is ClientException.NotInVpn -> Problem.NotInVpn(host)
        is ClientException.WrongCertificate -> Problem.WrongCertificate(host)
        is ClientException.Unreachable -> Problem.Unreachable(host, port.toInt(), reason)
        is ClientException.Server -> Problem.Server(status.toInt(), detail)
        is ClientException.Recording -> Problem.Recording(detail)
        is ClientException.TooOld -> Problem.TooOld
    }
