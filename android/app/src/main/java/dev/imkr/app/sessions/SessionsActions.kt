package dev.imkr.app.sessions

import dev.imkr.app.pane.PaneAddress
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

    /** Opens or shuts a group of the list, by its [Folds] key. */
    fun fold(
        key: String,
        open: Boolean,
    )

    /** Opens the settings; the machine lists this phone as [device]. */
    fun settings(device: String)
}
