package dev.imkr.app.notify

import android.content.Context
import androidx.core.content.edit
import uniffi.imkr_mobile.NoticeKind
import uniffi.imkr_mobile.PushTarget

/** The kinds that have a switch, in the order the settings show them. */
val SWITCHED = listOf(NoticeKind.WAITING, NoticeKind.QUESTION, NoticeKind.FAILED, NoticeKind.ACCOUNT, NoticeKind.DONE)

/** What the machine's `[push]` sends by default: everything but done. */
val DEFAULT_KINDS = setOf(NoticeKind.WAITING, NoticeKind.QUESTION, NoticeKind.FAILED, NoticeKind.ACCOUNT)

/** Whether notifications are [on], and of which [kinds]. */
data class NoticeChoice(
    val on: Boolean = false,
    val kinds: Set<NoticeKind> = DEFAULT_KINDS,
) {
    /** Whether a notice of [kind] is shown: a test always, while on. */
    fun shows(kind: NoticeKind): Boolean = on && (kind == NoticeKind.TEST || kind in kinds)
}

/** Where the choice and the push target are kept between starts of the app. */
interface NoticeStore {
    fun load(): NoticeChoice

    fun save(choice: NoticeChoice)

    /**
     * The `UnifiedPush` endpoint and Web Push keys the machine was told,
     * `null` without them. The endpoint and the auth secret never go
     * anywhere but to the paired machine, and never into a log.
     */
    var target: PushTarget?

    /** The last event the live connection got from [machine], to come back with. */
    fun after(machine: String): ULong?

    fun keepAfter(
        machine: String,
        id: ULong,
    )

    /**
     * Whether the event [id] of [machine] arrives for the first time, noting it:
     * one that came pushed and live is shown once.
     */
    fun firstTime(
        machine: String,
        id: ULong,
    ): Boolean
}

/** How many events [NoticeStore.firstTime] remembers: far more than arrive twice at once. */
const val REMEMBERED = 64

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

    override var target: PushTarget?
        get() {
            val endpoint = prefs.getString(ENDPOINT, null) ?: return null
            val p256dh = prefs.getString(P256DH, null) ?: return null
            return prefs.getString(AUTH, null)?.let { PushTarget(endpoint, p256dh, it) }
        }
        set(value) =
            prefs.edit {
                putString(ENDPOINT, value?.endpoint)
                putString(P256DH, value?.p256dh)
                putString(AUTH, value?.auth)
            }

    override fun after(machine: String): ULong? = prefs.getString(AFTER + machine, null)?.toULongOrNull()

    override fun keepAfter(
        machine: String,
        id: ULong,
    ) = prefs.edit { putString(AFTER + machine, id.toString()) }

    @Synchronized
    override fun firstTime(
        machine: String,
        id: ULong,
    ): Boolean {
        val event = "$id@$machine"
        val seen =
            prefs
                .getString(SEEN, "")
                .orEmpty()
                .split('\n')
                .filter(String::isNotEmpty)
        if (event in seen) return false
        prefs.edit { putString(SEEN, (seen + event).takeLast(REMEMBERED).joinToString("\n")) }
        return true
    }

    private companion object {
        const val AFTER = "after:"
        const val SEEN = "seen"
        const val ON = "on"
        const val ENDPOINT = "endpoint"
        const val P256DH = "p256dh"
        const val AUTH = "auth"
    }
}
