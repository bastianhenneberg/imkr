package dev.imkr.app.start

import uniffi.imkr_mobile.SessionStarts

/** What the "new session" screen asks for. */
interface NewSessionActions {
    fun back()

    fun choose(host: String?)

    fun into(folder: String)

    fun up()

    fun home()

    fun starts(starts: SessionStarts)

    fun start()
}
