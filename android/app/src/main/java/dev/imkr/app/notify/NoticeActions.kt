package dev.imkr.app.notify

import uniffi.imkr_mobile.NoticeKind

/** What the notification settings ask for. */
interface NoticeActions {
    /** Notifications on or off as a whole. */
    fun turn(on: Boolean)

    /** Notifications of [kind] on or off. */
    fun switch(
        kind: NoticeKind,
        on: Boolean,
    )

    /** To the system's setting that lets the live connection run in the background. */
    fun allowBackground()

    fun close()
}
