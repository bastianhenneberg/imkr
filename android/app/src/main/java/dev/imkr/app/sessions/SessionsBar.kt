package dev.imkr.app.sessions

/**
 * What the session list's bar is about: the paired [machine]; [device], the
 * name this phone was paired under, shown until the machine says what it
 * calls the phone now; and whether notifications are on ([notifying]).
 */
data class SessionsBar(
    val machine: String,
    val device: String,
    val notifying: Boolean,
)
