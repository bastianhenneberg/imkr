package dev.imkr.app.update

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageInstaller.SessionParams
import android.content.pm.PackageManager
import android.os.Build
import dev.imkr.app.ImkrApplication
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException
import java.security.MessageDigest

/** How Android's install session ended, if it did not fail. */
enum class Outcome {
    /** Installed; Android ends the app. */
    Installed,

    /** The person said no, or left Android's screen (to allow installing apps, too). */
    Declined,
}

/** Hands a checked APK to Android. */
fun interface Installer {
    /**
     * Gives [apk] to Android and returns how it ended. When Android wants
     * the person's yes, [ask] gets the screen to show. A failure is an
     * [UpdateFailure].
     */
    suspend fun install(
        apk: File,
        ask: (Intent) -> Unit,
    ): Outcome
}

/**
 * [Installer] through a [PackageInstaller] session: Android gets its own
 * copy, and its answers come back to [InstallResult].
 */
class SessionInstaller(
    private val context: Context,
    private val io: CoroutineDispatcher,
) : Installer {
    private val installer = context.packageManager.packageInstaller
    private val answers = MutableSharedFlow<Intent>(extraBufferCapacity = 8)

    /** What [InstallResult] gets from Android. */
    fun answer(intent: Intent) {
        answers.tryEmit(intent)
    }

    override suspend fun install(
        apk: File,
        ask: (Intent) -> Unit,
    ): Outcome {
        val id = withContext(io) { create(apk) }
        try {
            val end =
                answers
                    .onSubscription { withContext(io) { commit(id) } }
                    .filter { it.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1) == id }
                    .first { answer ->
                        val asking = answer.status() == PackageInstaller.STATUS_PENDING_USER_ACTION
                        if (asking) ask(answer.question() ?: throw UpdateFailure(UpdateProblem.NoInstaller))
                        !asking
                    }
            return when (val status = end.status()) {
                PackageInstaller.STATUS_SUCCESS -> Outcome.Installed
                PackageInstaller.STATUS_FAILURE_ABORTED -> Outcome.Declined
                else -> throw UpdateFailure(UpdateProblem.Installer(status))
            }
        } finally {
            abandon(id)
        }
    }

    private fun create(apk: File): Int {
        // What a run ended together with the app left behind.
        installer.mySessions.forEach { abandon(it.sessionId) }
        val params =
            SessionParams(SessionParams.MODE_FULL_INSTALL).apply {
                setAppPackageName(context.packageName)
                setSize(apk.length())
            }
        var id: Int? = null
        try {
            id = installer.createSession(params)
            installer.openSession(id).use { session ->
                session.openWrite("imkr", 0, apk.length()).use { sink ->
                    apk.inputStream().use { it.copyTo(sink) }
                    session.fsync(sink)
                }
            }
            return id
        } catch (failure: IOException) {
            id?.let(::abandon)
            throw UpdateFailure(UpdateProblem.Space, failure)
        }
    }

    private fun commit(id: Int) {
        // Mutable because Android writes the result into it; the target is fixed.
        val mutable = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
        val result =
            PendingIntent.getBroadcast(
                context,
                id,
                Intent(context, InstallResult::class.java),
                PendingIntent.FLAG_UPDATE_CURRENT or mutable,
            )
        installer.openSession(id).use { it.commit(result.intentSender) }
    }

    private fun abandon(id: Int) {
        try {
            installer.abandonSession(id)
        } catch (_: SecurityException) {
            // Already committed or gone.
        }
    }
}

private fun Intent.status() = getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)

private fun Intent.question(): Intent? =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
    } else {
        @Suppress("DEPRECATION") // The replacement came with Android 13.
        getParcelableExtra(Intent.EXTRA_INTENT)
    }

/** Android's answers about the install session. Not exported: only the system sends them. */
class InstallResult : BroadcastReceiver() {
    override fun onReceive(
        context: Context,
        intent: Intent,
    ) {
        (context.applicationContext as ImkrApplication).graph.installer.answer(intent)
    }
}

/** [packageRefusal] for the file [apk] as the update to [release] of the running app. */
fun PackageManager.refusal(
    apk: File,
    own: String,
    release: Release,
): Refusal? =
    packageRefusal(
        downloaded = getPackageArchiveInfo(apk.path, archiveFlags())?.toPackage(),
        installed = getPackageInfo(own, PackageManager.GET_SIGNING_CERTIFICATES).toPackage(),
        release = release,
    )

/**
 * Android 10 reads a file's certificates only with the old flag as well
 * (measured in RustyMail: signingInfo stays empty otherwise). The comparison
 * still uses signingInfo, never the old field Lint warns about.
 */
@Suppress("DEPRECATION") // GET_SIGNATURES: see above, only for Android 10.
private fun archiveFlags(): Int =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        PackageManager.GET_SIGNING_CERTIFICATES
    } else {
        PackageManager.GET_SIGNING_CERTIFICATES or PackageManager.GET_SIGNATURES
    }

private fun PackageInfo.toPackage() =
    Package(
        name = packageName,
        code = longVersionCode,
        version = versionName.orEmpty(),
        signers =
            signingInfo
                ?.apkContentsSigners
                .orEmpty()
                .map { MessageDigest.getInstance("SHA-256").digest(it.toByteArray()).toHex() }
                .toSet(),
    )

private fun ByteArray.toHex() = joinToString("") { "%02x".format(it) }
