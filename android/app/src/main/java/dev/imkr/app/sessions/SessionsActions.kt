package dev.imkr.app.sessions

import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.update.Release
import uniffi.imkr_mobile.Session

/** What the sessions screen asks for. */
interface SessionsActions {
    /** Pull to refresh, or retry after a failure. */
    fun refresh()

    /** Opens a pane under the title [label]. */
    fun open(
        at: PaneAddress,
        label: String,
    )

    /** Opens the question board of [session] (on [host] behind the machine). */
    fun questions(
        host: String?,
        session: String,
    )

    /** Marks [session] "later at the computer" ([on]), or takes the mark off. */
    fun later(
        session: Session,
        on: Boolean,
    )

    /** Closes [session], ending every program in it; the person was asked first. */
    fun close(session: Session)

    /** Opens the form for a new session. */
    fun newSession()

    /** Opens or shuts a group of the list, by its [Folds] key. */
    fun fold(
        key: String,
        open: Boolean,
    )

    /** Shows the sessions [filter] leaves. */
    fun filter(filter: ListFilter)

    /** Opens the settings; the machine lists this phone as [device]. */
    fun settings(device: String)

    /** Updates the app to [release], the machine's imkr. */
    fun update(release: Release)

    /** Stops downloading the update. */
    fun cancelUpdate()
}
