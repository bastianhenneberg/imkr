package dev.imkr.app.sessions

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.pluralStringResource
import dev.imkr.app.R

/** How long a state has lasted, as the sidebar shows it (src/sidebar.rs `age`). */
fun age(seconds: Long): String =
    when {
        seconds < SECONDS_PER_MINUTE -> "${seconds}s"
        seconds < SECONDS_PER_HOUR -> "${seconds / SECONDS_PER_MINUTE}m"
        seconds < SECONDS_PER_DAY -> "${seconds / SECONDS_PER_HOUR}h"
        else -> "${seconds / SECONDS_PER_DAY}d"
    }

/** How long a state has lasted, in words, in its largest whole unit. */
@Composable
internal fun since(seconds: Long): String =
    when {
        seconds < SECONDS_PER_MINUTE -> {
            pluralStringResource(R.plurals.since_seconds, seconds.toInt(), seconds)
        }

        seconds < SECONDS_PER_HOUR -> {
            val minutes = seconds / SECONDS_PER_MINUTE
            pluralStringResource(R.plurals.since_minutes, minutes.toInt(), minutes)
        }

        else -> {
            val hours = seconds / SECONDS_PER_HOUR
            pluralStringResource(R.plurals.since_hours, hours.toInt(), hours)
        }
    }

private const val SECONDS_PER_MINUTE = 60L
private const val SECONDS_PER_HOUR = 3600L
private const val SECONDS_PER_DAY = 86_400L
