package dev.imkr.app.pane

import uniffi.imkr_mobile.Session

/**
 * What a pane screen is about: its title [label], and once known its
 * [session], whose windows and layout show over the pane numbered [pane];
 * the layout only while [layout] (folded away to begin with). [notes] is the
 * number of notes on its notepad not handed to the agent yet.
 */
data class PaneHeading(
    val label: String,
    val session: Session? = null,
    val pane: ULong = 0u,
    val layout: Boolean = false,
    val notes: Int = 0,
)
