package dev.imkr.app.talk

import android.content.Context
import androidx.core.content.edit
import dev.imkr.app.pane.PaneAddress

/**
 * Which panes show the conversation instead of the terminal, kept across
 * restarts. The terminal is what a pane shows until the person asks for the
 * other.
 */
interface TalkChoice {
    fun of(at: PaneAddress): Boolean

    fun choose(
        at: PaneAddress,
        talk: Boolean,
    )

    /** The pairing is gone, and with it the panes chosen for. */
    fun clear()
}

/** In a file of the app's own; the app leaves all its data out of backups. */
class PreferencesTalkChoice(
    context: Context,
) : TalkChoice {
    private val preferences = context.getSharedPreferences("talk", Context.MODE_PRIVATE)

    override fun of(at: PaneAddress): Boolean = preferences.getBoolean(key(at), false)

    override fun choose(
        at: PaneAddress,
        talk: Boolean,
    ) = preferences.edit { if (talk) putBoolean(key(at), true) else remove(key(at)) }

    override fun clear() = preferences.edit { clear() }

    /** No machine or session name holds a line break. */
    private fun key(at: PaneAddress): String = listOf(at.host.orEmpty(), at.session, at.pane).joinToString("\n")
}
