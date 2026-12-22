package dev.imkr.app.update

import android.content.Intent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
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
 */
class Updater(
    private val scope: CoroutineScope,
    private val download: suspend (Release, (Int) -> Unit) -> File,
    private val refusal: suspend (File, Release) -> Refusal?,
    private val installer: Installer,
) {
    private val flow = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = flow.asStateFlow()

    private var run: Job? = null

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

    private suspend fun update(release: Release) {
        val apk = download(release) { flow.value = UpdateState.Downloading(release, it) }
        try {
            refusal(apk, release)?.let { throw UpdateFailure(UpdateProblem.Refused(it)) }
            flow.value = UpdateState.Installing(release)
            installer.install(apk) { flow.value = UpdateState.Asking(release, it) }
        } finally {
            apk.delete()
        }
    }
}
