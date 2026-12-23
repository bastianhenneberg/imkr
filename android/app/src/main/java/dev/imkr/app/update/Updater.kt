package dev.imkr.app.update

import android.content.Intent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import java.io.File

/** How far the update of the app is. */
sealed interface UpdateState {
    data object Idle : UpdateState

    /** Downloading [release]'s APK, [percent] of it there. */
    data class Downloading(
        val release: Release,
        val percent: Int,
    ) : UpdateState

    /** Checked and handed over; Android wants the person's yes on [question], shown once the app is in front. */
    data class Asking(
        val release: Release,
        val question: Intent,
    ) : UpdateState

    /** Android is installing, or waiting on its own screen. */
    data class Installing(
        val release: Release,
    ) : UpdateState

    data class Failed(
        val release: Release,
        val problem: UpdateProblem,
    ) : UpdateState
}

/**
 * From "update" to Android's question: download, check, hand over. Runs in
 * [scope], so it outlives a screen, and the downloaded file is always gone
 * afterwards. Once Android installs the new version, it ends the app.
 *
 * [mayInstall] is whether the app may install apps; [inFront] whether the
 * app is in front. The first time, Android's question sends the person to
 * its settings to allow installing apps ([detour]).
 */
class Updater(
    private val scope: CoroutineScope,
    private val download: suspend (Release, (Int) -> Unit) -> File,
    private val refusal: suspend (File, Release) -> Refusal?,
    private val installer: Installer,
    private val mayInstall: () -> Boolean,
    private val inFront: StateFlow<Boolean>,
) {
    private val flow = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = flow.asStateFlow()

    private var run: Job? = null

    /** How many of Android's questions the screen showed ([asked]). */
    private val shown = MutableStateFlow(0)

    /** Starts updating to [release], unless an update runs already. */
    fun start(release: Release) {
        val previous = run
        if (previous?.isActive == true) return
        run =
            scope.launch {
                previous?.cancelAndJoin()
                flow.value = UpdateState.Downloading(release, 0)
                var end: UpdateState = UpdateState.Idle
                try {
                    update(release)
                } catch (failure: UpdateFailure) {
                    currentCoroutineContext().ensureActive()
                    end = UpdateState.Failed(release, failure.problem)
                } finally {
                    flow.value = end
                }
            }
    }

    /** The screen showed Android's question. */
    fun asked() {
        flow.update { if (it is UpdateState.Asking) UpdateState.Installing(it.release) else it }
        shown.update { it + 1 }
    }

    /** Android's question could not be shown: no installer on this phone. */
    fun noInstaller() {
        val asking = flow.value as? UpdateState.Asking ?: return
        val asked = run
        scope.launch {
            asked?.cancelAndJoin()
            flow.value = UpdateState.Failed(asking.release, UpdateProblem.NoInstaller)
        }
    }

    /** Stops a download; Android's own screen is the person's to answer. */
    fun cancel() {
        run?.cancel()
    }

    private fun ask(
        release: Release,
        question: Intent,
    ) {
        flow.value = UpdateState.Asking(release, question)
    }

    /**
     * Installing apps is not allowed yet: Android's question sends the person
     * to its settings first. Back in the app, Android has either ended the
     * session (Android 36: after the settings' back arrow) or left it waiting
     * without an answer (after the back key). If installing was allowed in
     * between ([installAgain]), the question comes once more by itself — a
     * new session, or the waiting one's question again; if not, it ends
     * quietly, the waiting session abandoned.
     */
    private suspend fun detour(
        release: Release,
        apk: File,
    ): Unit =
        coroutineScope {
            var question: Intent? = null
            val ask = { asked: Intent ->
                question = asked
                ask(release, asked)
            }
            var again = true
            var back = backAfterNextQuestion()
            var install = async { installer.install(apk, ask) }
            while (true) {
                val outcome =
                    select {
                        install.onAwait { it }
                        back.onAwait { null }
                    }
                back.cancel()
                if (outcome == Outcome.Installed) return@coroutineScope
                inFront.first { it }
                if (!again || !installAgain(before = false, now = mayInstall())) {
                    // A waiting session is abandoned with it; an ended one is gone already.
                    install.cancel()
                    return@coroutineScope
                }
                again = false
                back = backAfterNextQuestion()
                if (outcome == Outcome.Declined) {
                    // Android ended the session: a new one.
                    install = async { installer.install(apk, ask) }
                } else {
                    // The session still waits: its question again.
                    question?.let(ask)
                }
            }
        }

    /** [returned] for the next question: counted now, before it is asked. */
    private fun CoroutineScope.backAfterNextQuestion(): Deferred<Unit> {
        val after = shown.value
        return async { returned(after) }
    }

    /**
     * Returns once the person is back in the app after the screen showed
     * Android's next question (more than [after] shown), without its answer.
     */
    private suspend fun returned(after: Int) {
        shown.first { it > after }
        inFront.first { !it }
        inFront.first { it }
    }

    private suspend fun update(release: Release) {
        val apk = download(release) { flow.value = UpdateState.Downloading(release, it) }
        try {
            refusal(apk, release)?.let { throw UpdateFailure(UpdateProblem.Refused(it)) }
            flow.value = UpdateState.Installing(release)
            if (mayInstall()) {
                // A no in Android's dialog is the person's: it stays one.
                installer.install(apk) { ask(release, it) }
            } else {
                detour(release, apk)
            }
        } finally {
            apk.delete()
        }
    }
}

/**
 * Whether a declined session goes to Android once more: only when installing
 * apps was allowed in between ([before] false, [now] true) — the settings
 * detour. A no in Android's own dialog leaves the permission as it was.
 */
fun installAgain(
    before: Boolean,
    now: Boolean,
): Boolean = !before && now
