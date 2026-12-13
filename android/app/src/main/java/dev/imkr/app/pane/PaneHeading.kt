package dev.imkr.app.pane

import uniffi.imkr_mobile.Session

/**
 * What a pane screen is about: its title [label], and once known its
 * [session], whose windows and layout show over the pane numbered [pane];
 * the layout only while [layout] (folded away to begin with). [notes] is the
 * number of notes on its notepad not handed to the agent yet. [change]: a
 * split or close from here on its way, or why the last one failed.
 * [waiting]: the other sessions that wait for the person, the next one to
 * go to first.
 */
data class PaneHeading(
    val label: String,
    val session: Session? = null,
    val pane: ULong = 0u,
    val layout: Boolean = false,
    val notes: Int = 0,
    val change: Changes = Changes(),
    val waiting: List<Session> = emptyList(),
)

/**
 * The notes of [pane] waiting for its agent: as its notepad was last [read]
 * here, else as the machine counted them in [session]'s list.
 */
fun notesWaiting(
    read: Int?,
    session: Session?,
    pane: ULong,
): Int {
    val counted = session?.panes?.firstOrNull { it.id == pane }
    return read ?: counted?.notes?.toInt() ?: 0
}
