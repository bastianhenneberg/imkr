package dev.imkr.app.settings

private val PLAIN = Regex("[A-Za-z0-9._+-]+")

/**
 * [word] as one word for a POSIX shell, for a command the person types on the
 * machine: device names may hold spaces, quotes or `$`.
 */
fun shellQuoted(word: String): String = if (PLAIN.matches(word)) word else "'" + word.replace("'", "'\\''") + "'"
