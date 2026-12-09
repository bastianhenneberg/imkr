package dev.imkr.app.sessions

import dev.imkr.app.pane.PaneAddress

/** What the sessions screen asks for. */
interface SessionsActions {
    /** Pull to refresh, or retry after a failure. */
    fun refresh()

    /** Opens a pane under the title [label]. */
    fun open(
        at: PaneAddress,
        label: String,
    )

    /** Forgets the pairing on this phone. */
    fun unpair()
}
