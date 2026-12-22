@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.update

import android.content.Intent
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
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
    private val answer = CompletableDeferred<Unit>()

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
            answer.await()
        },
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
            answer.complete(Unit)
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
            answer.completeExceptionally(UpdateFailure(UpdateProblem.Installer(1)))
            assertEquals(UpdateState.Failed(release, UpdateProblem.Installer(1)), updater.state.value)
        }
}
