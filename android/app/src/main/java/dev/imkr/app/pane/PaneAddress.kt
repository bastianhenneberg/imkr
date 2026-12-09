package dev.imkr.app.pane

/** A pane: [host] is `null` on the paired machine itself, else the machine it reaches. */
data class PaneAddress(
    val host: String?,
    val session: String,
    val pane: ULong,
)
