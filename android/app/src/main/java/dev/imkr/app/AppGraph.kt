package dev.imkr.app

import android.content.Context
import android.os.SystemClock
import android.os.storage.StorageManager
import dev.imkr.app.core.Core
import dev.imkr.app.core.RustCore
import dev.imkr.app.notify.Background
import dev.imkr.app.notify.LiveControl
import dev.imkr.app.notify.NoticeStore
import dev.imkr.app.notify.PreferencesNoticeStore
import dev.imkr.app.notify.PushPlatform
import dev.imkr.app.notify.Pushes
import dev.imkr.app.notify.ServiceLiveControl
import dev.imkr.app.notify.SystemBackground
import dev.imkr.app.notify.SystemNotifier
import dev.imkr.app.notify.UnifiedPushPlatform
import dev.imkr.app.notify.askedText
import dev.imkr.app.pairing.FilePairingLog
import dev.imkr.app.pairing.KeystorePairingStore
import dev.imkr.app.pairing.PairingLog
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.SharedPairingStore
import dev.imkr.app.pane.AudioMicrophone
import dev.imkr.app.pane.Drafts
import dev.imkr.app.pane.Microphone
import dev.imkr.app.pane.PhoneSizeStore
import dev.imkr.app.pane.PreferencesDrafts
import dev.imkr.app.pane.PreferencesPhoneSizeStore
import dev.imkr.app.sessions.AnswersButton
import dev.imkr.app.sessions.FoldStore
import dev.imkr.app.sessions.PreferencesAnswersButton
import dev.imkr.app.sessions.PreferencesFoldStore
import dev.imkr.app.start.Launches
import dev.imkr.app.talk.PreferencesTalkChoice
import dev.imkr.app.talk.TalkChoice
import dev.imkr.app.update.Download
import dev.imkr.app.update.SessionInstaller
import dev.imkr.app.update.Updater
import dev.imkr.app.update.refusal
import dev.imkr.app.update.updateSource
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.State
import java.io.File

/**
 * What the screens are built from: the core, the stored pairing, where blocking
 * calls run, the session list's open and shut groups and its filter, the
 * machine's latest answer, whether panes take the phone's size, the app's own
 * version, and notifications.
 */
class AppGraph(
    context: Context,
    val core: Core = RustCore,
    val io: CoroutineDispatcher = Dispatchers.IO,
    val folds: FoldStore = PreferencesFoldStore(context),
    val appVersion: String = context.getString(R.string.app_version),
) {
    /** What happened to the stored pairing, shown when it cannot be read. */
    val pairingLog: PairingLog = FilePairingLog(File(context.noBackupFilesDir, "pairing-log"), appVersion)

    /** The one store of the pairing every part of the app reads. */
    val store: PairingStore =
        SharedPairingStore(KeystorePairingStore(File(context.noBackupFilesDir, "pairing"), pairingLog))

    /** The machine's latest answer, for the session list and the window tabs over a pane. */
    val seen = MutableStateFlow<State?>(null)

    /** What dictation records with. */
    val microphone: Microphone = AudioMicrophone(context, io)

    /** Whether panes take the phone's size, kept between starts. */
    val phoneSize: PhoneSizeStore = PreferencesPhoneSizeStore(context)

    /** Whether the session list has the button for a keeper's answers. */
    val answersButton: AnswersButton by lazy { PreferencesAnswersButton(context) }

    /** What was written for a pane and not sent. */
    val drafts: Drafts = PreferencesDrafts(context)

    /** Which panes show the conversation instead of the terminal. */
    val talks: TalkChoice = PreferencesTalkChoice(context)

    /** The notification choice and push target, kept between starts. */
    val notices: NoticeStore = PreferencesNoticeStore(context)

    /** The push distributors on the phone. */
    val push: PushPlatform = UnifiedPushPlatform

    /**
     * For calls that outlive a screen: telling the machine where notifications go,
     * giving a pane its own size back, reading a keeper's question for its notification.
     */
    val scope = CoroutineScope(SupervisorJob())

    val notifier = SystemNotifier(context, notices, scope, io) { askedText(core, store, it) }

    /** The sessions being started, whether their form is still open or not. */
    val launches = Launches(scope, io, seen, SystemClock::elapsedRealtime, notifier::launched)

    val pushes = Pushes(core, store, notices, notifier, scope, io)

    /** The live connection, while notifications are on. */
    val live: LiveControl = ServiceLiveControl(context)

    /** Whether Android lets it run in the background. */
    val background: Background = SystemBackground

    /** Whether the app is in front (resumed): set by [MainActivity]. */
    val inFront = MutableStateFlow(false)

    /** Hands a new version to Android. */
    val installer = SessionInstaller(context, io)

    /** Downloads and checks a release's APK. */
    val download =
        Download(
            dir = File(context.cacheDir, "update"),
            io = io,
            source = context.updateSource(),
            // Frees other apps' caches for it if needed.
            reserve = context.getSystemService(StorageManager::class.java)::allocateBytes,
        )

    /** Updates the app to the machine's imkr, from download to Android's question. */
    val updater =
        Updater(
            scope = scope,
            download = download::fetch,
            refusal = { apk, release ->
                withContext(io) { context.packageManager.refusal(apk, context.packageName, release) }
            },
            installer = installer,
            mayInstall = { context.packageManager.canRequestPackageInstalls() },
            inFront = inFront,
        )
}
