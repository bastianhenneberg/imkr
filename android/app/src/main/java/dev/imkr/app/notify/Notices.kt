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
import dev.imkr.app.core.Answer
import dev.imkr.app.navigation.Route
import dev.imkr.app.navigation.paneOf
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.start.Launch
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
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
    QUESTIONS("questions", R.string.channel_questions, NotificationManager.IMPORTANCE_HIGH),
    ;

    companion object {
        /** The channel of [kind]; a test arrives where waiting agents do, to show that it would. */
        fun of(kind: NoticeKind): NoticeChannel =
            when (kind) {
                NoticeKind.WAITING, NoticeKind.TEST -> WAITS
                NoticeKind.FAILED -> FAILED
                NoticeKind.ACCOUNT -> ACCOUNT
                NoticeKind.DONE -> DONE
                NoticeKind.QUESTION -> QUESTIONS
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
    /** The pane or question a tap opens; `null` opens the app (a test). */
    val open: Route?,
    /** All of it, when the title cannot hold it: a keeper's question. */
    val whole: String? = null,
)

/**
 * [notice] as a notification. A keeper's question comes with its number
 * only; [asked] is its text, read from the machine, if that worked.
 */
fun shown(
    context: Context,
    notice: Notice,
    asked: String? = null,
): Shown =
    when (notice.kind) {
        NoticeKind.QUESTION -> {
            asking(context, notice, asked)
        }

        NoticeKind.TEST -> {
            Shown(
                channel = NoticeChannel.WAITS,
                title = context.getString(R.string.notice_test_title, notice.machine),
                text = context.getString(R.string.notice_test_text),
                id = TEST_ID,
                open = null,
            )
        }

        else -> {
            val at = PaneAddress(notice.host, notice.session, notice.pane)
            Shown(
                channel = NoticeChannel.of(notice.kind),
                title = context.getString(R.string.notice_title, notice.agent, notice.text),
                text = context.getString(R.string.notice_text, notice.session, notice.machine, notice.window.toInt()),
                id = at.hashCode(),
                open = Route.Pane(at, context.getString(R.string.pane_label, notice.agent, notice.session)),
            )
        }
    }

/** What came of [launch], started in the background; `null` while it is starting. */
fun shown(
    context: Context,
    launch: Launch,
): Shown? {
    val outcome = launch.outcome ?: return null
    val started = (outcome as? Answer.Ok)?.value
    val (title, channel) =
        when {
            started == null -> R.string.launch_not_started to NoticeChannel.FAILED
            started.asking -> R.string.launch_asks to NoticeChannel.WAITS
            else -> R.string.launch_ready to NoticeChannel.DONE
        }
    val open = started?.let { paneOf(it, launch.asked.starts, context.resources) }
    return Shown(
        channel = channel,
        title = context.getString(title, launch.name),
        text = context.getString(R.string.launch_on, launch.machine),
        id = open?.at?.hashCode() ?: listOf("launch", launch.id).hashCode(),
        open = open,
    )
}

/** A keeper's question: its first line in the title, all of it when opened, one notification per question. */
private fun asking(
    context: Context,
    notice: Notice,
    asked: String?,
): Shown {
    val number = notice.question?.toInt() ?: 0
    val title =
        asked?.let { context.getString(R.string.notice_question_title, notice.session, it.lineSequence().first()) }
    return Shown(
        channel = NoticeChannel.QUESTIONS,
        title = title ?: context.getString(R.string.notice_question_number, notice.session, number),
        text = context.getString(R.string.notice_question_text, number, notice.machine),
        id = listOf(notice.host, notice.session, "F", number).hashCode(),
        open = Route.Questions(notice.host, notice.session, notice.question),
        whole = asked,
    )
}

/** The quiet channel of the notification the live connection shows while it runs. */
const val LIVE_CHANNEL = "live"

/** Low: in the shade, without a sound or an icon in the status bar. */
private const val IMPORTANCE_LIVE = NotificationManager.IMPORTANCE_LOW

/** What a tap on a notification hands to [MainActivity]: the pane to open. */
const val ACTION_OPEN_PANE = "dev.imkr.app.OPEN_PANE"

/** The same for a keeper's question: its board, the question open. */
const val ACTION_OPEN_QUESTION = "dev.imkr.app.OPEN_QUESTION"
private const val EXTRA_HOST = "host"
private const val EXTRA_SESSION = "session"
private const val EXTRA_PANE = "pane"
private const val EXTRA_LABEL = "label"
private const val EXTRA_QUESTION = "question"
private const val TEST_ID = 0

/** The intent a tap on [shown] starts: the app, at the pane or question if there is one. */
fun tapIntent(
    context: Context,
    shown: Shown,
): Intent {
    val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    return when (val open = shown.open) {
        is Route.Pane -> {
            intent
                .setAction(ACTION_OPEN_PANE)
                .putExtra(EXTRA_HOST, open.at.host)
                .putExtra(EXTRA_SESSION, open.at.session)
                .putExtra(EXTRA_PANE, open.at.pane.toLong())
                .putExtra(EXTRA_LABEL, open.label)
        }

        is Route.Questions -> {
            intent
                .setAction(ACTION_OPEN_QUESTION)
                .putExtra(EXTRA_HOST, open.host)
                .putExtra(EXTRA_SESSION, open.session)
                .putExtra(EXTRA_QUESTION, open.open?.toLong() ?: -1L)
        }

        else -> {
            intent
        }
    }
}

/** The pane or question an intent from [tapIntent] asks to open, `null` for any other intent. */
fun tapped(intent: Intent): Route? {
    val session = intent.getStringExtra(EXTRA_SESSION) ?: return null
    val host = intent.getStringExtra(EXTRA_HOST)
    val pane = intent.getLongExtra(EXTRA_PANE, -1L)
    val question = intent.getLongExtra(EXTRA_QUESTION, -1L)
    return when {
        intent.action == ACTION_OPEN_PANE && pane >= 0 -> {
            Route.Pane(PaneAddress(host, session, pane.toULong()), intent.getStringExtra(EXTRA_LABEL) ?: session)
        }

        intent.action == ACTION_OPEN_QUESTION -> {
            Route.Questions(host, session, question.takeIf { it in 0..UInt.MAX_VALUE.toLong() }?.toUInt())
        }

        else -> {
            null
        }
    }
}

/** Shows notices as the person chose. */
fun interface Notifier {
    fun show(notice: Notice)
}

/**
 * [Notifier] through the system's notifications. A keeper's question is
 * shown once [asked] read its text, on [io] in [scope]: the notice brings
 * only its number, and the text goes no other way than the pairing's own
 * connection.
 */
class SystemNotifier(
    private val context: Context,
    private val store: NoticeStore,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val asked: (Notice) -> String?,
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
        if (notice.kind == NoticeKind.QUESTION) {
            scope.launch(io) { post(shown(context, notice, asked(notice))) }
        } else {
            post(shown(context, notice))
        }
    }

    /** A session started in the background is through: ready, asking, or not started. */
    fun launched(launch: Launch) {
        val shown = shown(context, launch) ?: return
        if (store.load().on && manager.areNotificationsEnabled()) post(shown)
    }

    private fun post(shown: Shown) {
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
                .apply { shown.whole?.let { style = Notification.BigTextStyle().bigText(it) } }
                .setContentIntent(tap)
                .setAutoCancel(true)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .build()
        manager.notify(shown.id, notification)
    }
}
