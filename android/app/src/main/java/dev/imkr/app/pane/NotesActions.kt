package dev.imkr.app.pane

/** What the notepad asks for. */
interface NotesActions {
    /** Adds the draft as a note. */
    fun add()

    /** Hands note [index] to the agent. */
    fun send(index: Int)

    /** Removes note [index]. */
    fun remove(index: Int)

    fun close()
}
