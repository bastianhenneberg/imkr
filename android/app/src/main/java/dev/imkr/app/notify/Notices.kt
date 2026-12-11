package dev.imkr.app.notify

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.annotation.StringRes
import dev.imkr.app.MainActivity
import dev.imkr.app.R
import dev.imkr.app.navigation.Route
import dev.imkr.app.pane.PaneAddress
import uniffi.imkr_mobile.Notice
import uniffi.imkr_mobile.NoticeKind

/** A channel per kind, so each can be silenced or made louder in the system's settings. */
enum class NoticeChannel(
    val id: String,
    @param:StringRes val title: Int,
    val importance: Int,
) {
    WAITS("waits", R.string.channel_waits, NotificationManager.IMPORTANCE_HIGH),
    FAILED("failed", R.string.channel_failed, NotificationManager.IMPORTANCE_HIGH),
    ACCOUNT("account", R.string.channel_account, NotificationManager.IMPORTANCE_DEFAULT),
    DONE("done", R.string.channel_done, NotificationManager.IMPORTANCE_DEFAULT),
    ;

    companion object {
        /** The channel of [kind]; a test arrives where waiting agents do, to show that it would. */
        fun of(kind: NoticeKind): NoticeChannel =
            when (kind) {
                NoticeKind.WAITING, NoticeKind.TEST, NoticeKind.QUESTION -> WAITS
                NoticeKind.FAILED -> FAILED
                NoticeKind.ACCOUNT -> ACCOUNT
                NoticeKind.DONE -> DONE
            }
    }
}

/** What a notice looks like as a notification, and where a tap goes. */
data class Shown(
    val channel: NoticeChannel,
    val title: String,
    val text: String,
    /** One notification per pane: a newer notice replaces the older. */
    val id: Int,
    /** The pane a tap opens; `null` opens the app (a test). */
    val open: Route.Pane?,
)

/** [notice] as a notification. */
fun shown(
    context: Context,
    notice: Notice,
): Shown {
    if (notice.kind == NoticeKind.TEST) {
        return Shown(
            channel = NoticeChannel.WAITS,
            title = context.getString(R.string.notice_test_title, notice.machine),
            text = context.getString(R.string.notice_test_text),
            id = TEST_ID,
            open = null,
        )
    }
    val at = PaneAddress(notice.host, notice.session, notice.pane)
    return Shown(
        channel = NoticeChannel.of(notice.kind),
        title = context.getString(R.string.notice_title, notice.agent, notice.text),
        text = context.getString(R.string.notice_text, notice.session, notice.machine, notice.window.toInt()),
        id = at.hashCode(),
        open = Route.Pane(at, context.getString(R.string.pane_label, notice.agent, notice.session)),
    )
}

/** The quiet channel of the notification the live connection shows while it runs. */
const val LIVE_CHANNEL = "live"

/** Low: in the shade, without a sound or an icon in the status bar. */
private const val IMPORTANCE_LIVE = NotificationManager.IMPORTANCE_LOW

/** What a tap on a notification hands to [MainActivity]: the pane to open. */
const val ACTION_OPEN_PANE = "dev.imkr.app.OPEN_PANE"
private const val EXTRA_HOST = "host"
private const val EXTRA_SESSION = "session"
private const val EXTRA_PANE = "pane"
private const val EXTRA_LABEL = "label"
private const val TEST_ID = 0

/** The intent a tap on [shown] starts: the app, at the pane if there is one. */
fun tapIntent(
    context: Context,
    shown: Shown,
): Intent {
    val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    val pane = shown.open ?: return intent
    return intent
        .setAction(ACTION_OPEN_PANE)
        .putExtra(EXTRA_HOST, pane.at.host)
        .putExtra(EXTRA_SESSION, pane.at.session)
        .putExtra(EXTRA_PANE, pane.at.pane.toLong())
        .putExtra(EXTRA_LABEL, pane.label)
}

/** The pane an intent from [tapIntent] asks to open, `null` for any other intent. */
fun openedPane(intent: Intent): Route.Pane? {
    val session = intent.getStringExtra(EXTRA_SESSION)
    val pane = intent.getLongExtra(EXTRA_PANE, -1L)
    if (intent.action != ACTION_OPEN_PANE || session == null || pane < 0) return null
    return Route.Pane(
        PaneAddress(intent.getStringExtra(EXTRA_HOST), session, pane.toULong()),
        intent.getStringExtra(EXTRA_LABEL) ?: session,
    )
}

/** Shows notices as the person chose. */
fun interface Notifier {
    fun show(notice: Notice)
}

/** [Notifier] through the system's notifications. */
class SystemNotifier(
    private val context: Context,
    private val store: NoticeStore,
) : Notifier {
    private val manager = context.getSystemService(NotificationManager::class.java)

    /** Makes the channels; again is harmless, and keeps what the person changed in them. */
    fun createChannels() {
        manager.createNotificationChannels(
            NoticeChannel.entries.map { NotificationChannel(it.id, context.getString(it.title), it.importance) } +
                NotificationChannel(LIVE_CHANNEL, context.getString(R.string.channel_live), IMPORTANCE_LIVE),
        )
    }

    override fun show(notice: Notice) {
        if (!store.load().shows(notice.kind) || !manager.areNotificationsEnabled()) return
        // Pushed and live: the second arrival of an event is dropped.
        val id = notice.id
        if (id != null && !store.firstTime(notice.machine, id)) return
        val shown = shown(context, notice)
        val tap =
            PendingIntent.getActivity(
                context,
                shown.id,
                tapIntent(context, shown),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        val notification =
            Notification
                .Builder(context, shown.channel.id)
                .setSmallIcon(R.drawable.ic_notice)
                .setContentTitle(shown.title)
                .setContentText(shown.text)
                .setContentIntent(tap)
                .setAutoCancel(true)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .build()
        manager.notify(shown.id, notification)
    }
}
