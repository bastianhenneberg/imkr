package dev.imkr.app.pane

import android.content.Context
import androidx.compose.foundation.text.input.TextFieldState
import androidx.core.content.edit

/** What was written for a pane and not sent, kept when its screen is left and across restarts. */
interface Drafts {
    /** The draft of the pane [at]; empty if there is none. */
    fun of(at: PaneAddress): String

    /** Keeps [text] as the pane's draft; an empty one is none. */
    fun keep(
        at: PaneAddress,
        text: String,
    )

    /** The pairing is gone, and with it the panes the drafts were for. */
    fun clear()
}

/** Keeps what [written] holds for the pane [at] in [drafts] once it is left; what reached the pane is no draft. */
class Unsent(
    private val drafts: Drafts,
    private val at: PaneAddress,
    private val written: TextFieldState,
) {
    /** The text that reached the pane, until the input is cleared of it. */
    @Volatile private var arrived: String? = null

    fun keep() =
        drafts.keep(
            at,
            written.text
                .toString()
                .takeIf { it != arrived }
                .orEmpty(),
        )

    /** [text] reached the pane, maybe after it was left. */
    fun arrived(text: String) {
        arrived = text
        if (drafts.of(at) == text) drafts.keep(at, "")
    }

    fun cleared() {
        arrived = null
    }
}

/** In a file of the app's own; the app leaves all its data out of backups. */
class PreferencesDrafts(
    context: Context,
) : Drafts {
    private val preferences = context.getSharedPreferences("drafts", Context.MODE_PRIVATE)

    override fun of(at: PaneAddress): String = preferences.getString(key(at), null).orEmpty()

    override fun keep(
        at: PaneAddress,
        text: String,
    ) = preferences.edit { if (text.isEmpty()) remove(key(at)) else putString(key(at), text) }

    override fun clear() = preferences.edit { clear() }

    /** No machine or session name holds a line break. */
    private fun key(at: PaneAddress): String = listOf(at.host.orEmpty(), at.session, at.pane).joinToString("\n")
}
