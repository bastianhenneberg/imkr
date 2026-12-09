package dev.imkr.app.pane

import uniffi.imkr_mobile.PaneKey

/** What the pane screen asks for. */
interface PaneActions {
    /** Types the draft into the pane, followed by Enter if [enter]. */
    fun send(enter: Boolean)

    /** Types [key] into the pane. */
    fun key(key: PaneKey)

    fun back()
}
