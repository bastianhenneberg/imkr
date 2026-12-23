@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.update

import android.content.Intent
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import java.io.File

/** Robolectric for [Intent], the installer's question. */
@RunWith(RobolectricTestRunner::class)
class UpdaterTest {
    @get:Rule val temp = TemporaryFolder()

    private val release = Release(0, 21, 218)
    private val question = Intent("android.content.pm.action.CONFIRM_INSTALL")
    private val installed = mutableListOf<File>()
    private val answers = Channel<Result<Outcome>>(Channel.UNLIMITED)

    /** Whether the app may install apps; the settings detour turns it on. */
    private var allowed = true

    /** Whether the app is in front; Android's question covers it. */
    private val inFront = MutableStateFlow(true)

    private fun TestScope.updater(
        refusal: Refusal? = null,
        download: suspend (Release, (Int) -> Unit) -> File = { _, progress ->
            progress(50)
            temp.newFile("imkr-android.apk")
        },
    ) = Updater(
        scope = backgroundScope,
        download = download,
        refusal = { _, _ -> refusal },
        installer = { apk, ask ->
            installed += apk
            ask(question)
            answers.receive().getOrThrow()
        },
        mayInstall = { allowed },
        inFront = inFront,
    )

    @Test
    fun `a checked download goes to Android, whose question is shown once`() =
        runTest(UnconfinedTestDispatcher()) {
            val updater = updater()
            updater.start(release)
            assertEquals(UpdateState.Asking(release, question), updater.state.value)
            updater.asked()
            assertEquals(UpdateState.Installing(release), updater.state.value)
            // "No" on Android's screen: back to the offer, the file gone.
            answers.trySend(Result.success(Outcome.Declined))
            assertEquals(UpdateState.Idle, updater.state.value)
            assertFalse(installed.single().exists())
        }

    @Test
    fun `a refused download never reaches Android and is deleted`() =
        runTest(UnconfinedTestDispatcher()) {
            var file: File? = null
            val updater = updater(Refusal.ChecksumMismatch) { _, _ -> temp.newFile("x.apk").also { file = it } }
            updater.start(release)
            val refused = UpdateProblem.Refused(Refusal.ChecksumMismatch)
            assertEquals(UpdateState.Failed(release, refused), updater.state.value)
            assertEquals(emptyList<File>(), installed)
            assertFalse(file!!.exists())
        }

    @Test
    fun `a failed download says why`() =
        runTest(UnconfinedTestDispatcher()) {
            val updater = updater { _, _ -> throw UpdateFailure(UpdateProblem.Server(503)) }
            updater.start(release)
            assertEquals(UpdateState.Failed(release, UpdateProblem.Server(503)), updater.state.value)
        }

    @Test
    fun `a cancelled download goes back to the offer`() =
        runTest(UnconfinedTestDispatcher()) {
            val updater =
                updater { _, progress ->
                    progress(10)
                    awaitCancellation()
                }
            updater.start(release)
            assertEquals(UpdateState.Downloading(release, 10), updater.state.value)
            updater.cancel()
            assertEquals(UpdateState.Idle, updater.state.value)
        }

    @Test
    fun `Android's refusal is shown`() =
        runTest(UnconfinedTestDispatcher()) {
            val updater = updater()
            updater.start(release)
            answers.trySend(Result.failure(UpdateFailure(UpdateProblem.Installer(1))))
            assertEquals(UpdateState.Failed(release, UpdateProblem.Installer(1)), updater.state.value)
        }

    /** The screen shows Android's question, which covers the app. */
    private fun Updater.showQuestion() {
        asked()
        inFront.value = false
    }

    @Test
    fun `allowed in the settings and the session ended, a new one asks by itself`() =
        runTest(UnconfinedTestDispatcher()) {
            allowed = false
            val updater = updater()
            updater.start(release)
            updater.showQuestion()
            // Android ended the session while the person was in its settings.
            answers.trySend(Result.success(Outcome.Declined))
            allowed = true
            assertEquals(UpdateState.Installing(release), updater.state.value)
            inFront.value = true
            assertEquals(UpdateState.Asking(release, question), updater.state.value)
            assertEquals(2, installed.size)
            assertEquals(installed[0], installed[1])
            // A no this time stays a no: no third question.
            updater.showQuestion()
            answers.trySend(Result.success(Outcome.Declined))
            inFront.value = true
            assertEquals(UpdateState.Idle, updater.state.value)
            assertEquals(2, installed.size)
            assertFalse(installed[0].exists())
        }

    @Test
    fun `allowed in the settings and the session left waiting, its question comes again by itself`() =
        runTest(UnconfinedTestDispatcher()) {
            allowed = false
            val updater = updater()
            updater.start(release)
            updater.showQuestion()
            allowed = true
            // Back without Android's answer.
            inFront.value = true
            assertEquals(UpdateState.Asking(release, question), updater.state.value)
            assertEquals(1, installed.size)
            // Back without an answer once more: the session ends quietly.
            updater.showQuestion()
            inFront.value = true
            assertEquals(UpdateState.Idle, updater.state.value)
        }

    @Test
    fun `not allowed in the settings, or a no while allowed, is not asked again`() =
        runTest(UnconfinedTestDispatcher()) {
            allowed = false
            val updater = updater()
            updater.start(release)
            updater.showQuestion()
            inFront.value = true
            assertEquals(UpdateState.Idle, updater.state.value)
            assertEquals(1, installed.size)
            // Allowed from the start, a no is the person's.
            allowed = true
            updater.start(release)
            updater.showQuestion()
            answers.trySend(Result.success(Outcome.Declined))
            inFront.value = true
            assertEquals(UpdateState.Idle, updater.state.value)
            assertEquals(2, installed.size)
            assertFalse(installAgain(before = true, now = true))
            assertFalse(installAgain(before = false, now = false))
        }
}
