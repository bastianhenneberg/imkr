package dev.imkr.app.notify

import android.content.Context
import androidx.core.content.edit
import uniffi.imkr_mobile.NoticeKind

/** The kinds that have a switch, in the order the settings show them. */
val SWITCHED = listOf(NoticeKind.WAITING, NoticeKind.FAILED, NoticeKind.ACCOUNT, NoticeKind.DONE)

/** What the machine's `[push]` sends by default: everything but done. */
val DEFAULT_KINDS = setOf(NoticeKind.WAITING, NoticeKind.FAILED, NoticeKind.ACCOUNT)

/** Whether notifications are [on], and of which [kinds]. */
data class NoticeChoice(
    val on: Boolean = false,
    val kinds: Set<NoticeKind> = DEFAULT_KINDS,
) {
    /** Whether a notice of [kind] is shown: a test always, while on. */
    fun shows(kind: NoticeKind): Boolean = on && (kind == NoticeKind.TEST || kind in kinds)
}

/** Where the choice and the push endpoint are kept between starts of the app. */
interface NoticeStore {
    fun load(): NoticeChoice

    fun save(choice: NoticeChoice)

    /**
     * The `UnifiedPush` endpoint the machine was told, `null` without one.
     * Whoever has it can show this phone a notification: it never goes
     * anywhere but to the paired machine, and never into a log.
     */
    var endpoint: String?
}

/**
 * [NoticeStore] in the app's own preferences, which never leave the phone
 * (no backup, no device transfer: res/xml/data_extraction_rules.xml).
 */
class PreferencesNoticeStore(
    context: Context,
) : NoticeStore {
    private val prefs = context.getSharedPreferences("notices", Context.MODE_PRIVATE)

    override fun load(): NoticeChoice =
        NoticeChoice(
            on = prefs.getBoolean(ON, false),
            kinds = SWITCHED.filter { prefs.getBoolean(it.name, it in DEFAULT_KINDS) }.toSet(),
        )

    override fun save(choice: NoticeChoice) {
        prefs.edit {
            putBoolean(ON, choice.on)
            SWITCHED.forEach { putBoolean(it.name, it in choice.kinds) }
        }
    }

    override var endpoint: String?
        get() = prefs.getString(ENDPOINT, null)
        set(value) = prefs.edit { putString(ENDPOINT, value) }

    private companion object {
        const val ON = "on"
        const val ENDPOINT = "endpoint"
    }
}
