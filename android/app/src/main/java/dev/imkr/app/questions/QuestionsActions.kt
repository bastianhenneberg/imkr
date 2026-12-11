package dev.imkr.app.questions

/** What the questions screen asks for. */
interface QuestionsActions {
    fun refresh()

    fun open(entry: Entry)

    fun close()

    fun recommend()

    fun answer()

    fun back()
}
