package dev.imkr.app.answers

/** What the answers screen asks for. */
interface AnswersActions {
    fun refresh()

    /** Shows answer A[id] whole. */
    fun open(id: UInt)

    /** Back to the list. */
    fun close()

    /** Sends the draft to the keeper, as a reply to the answer shown. */
    fun reply()

    /** Back to where the answers were opened from. */
    fun back()
}
