package dev.imkr.app.talk

/** What the conversation asks for. */
interface TalkActions {
    /** What was said before the first row. */
    fun older()

    /** All of the row or step at [order]. */
    fun open(order: ULong)

    /** What was opened is put away. */
    fun shut()

    /** Shows the terminal instead. */
    fun terminal()
}
