@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import android.content.Context
import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.testing.viewModelScenario
import androidx.test.core.app.ApplicationProvider
import dev.imkr.app.DICTATION_BYTES
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeDrafts
import dev.imkr.app.FakeMicrophone
import dev.imkr.app.FakePhoneSizeStore
import dev.imkr.app.FakeTalkChoice
import dev.imkr.app.FakeWatch
import dev.imkr.app.MainDispatcherRule
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.ClientException
import kotlin.time.Duration.Companion.seconds

/**
 * The screen locked mid-dictation, and Android ended the app in the background
 * (#1917): the draft, what was dictated into it included, is there again.
 */
@RunWith(RobolectricTestRunner::class)
class DraftKeptTest {
    @get:Rule val main = MainDispatcherRule()

    private val client =
        FakeClient().apply {
            watching = { it.updates.put(FakeWatch.TOO_OLD) }
            dictating = { true }
            spoken = { "und diktiert" }
        }

    private val drafts = FakeDrafts()

    @Test
    fun `the draft survives Android ending the app, and is not sent`() =
        runTest(main.dispatcher) {
            val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)
            val microphone = FakeMicrophone()
            val at = PaneAddress(null, "work", 1u)
            val scenario =
                viewModelScenario {
                    val phone =
                        OnThePhone(
                            FakePhoneSizeStore(),
                            microphone,
                            DICTATION_BYTES,
                            createSavedStateHandle(),
                            drafts,
                            FakeTalkChoice(),
                        )
                    PaneViewModel(client, main.dispatcher, at, phone, leaving)
                }
            // Made at the first look: then it asks the machine whether it dictates.
            val before = scenario.viewModel
            runCurrent()
            assertTrue(before.dictation.state.value.offered)
            before.draft.edit { append("getippt") }
            before.dictation.take(DictateStep.Start)
            before.dictation.take(DictateStep.Lock)
            advanceTimeBy(5.seconds)
            before.dictation.take(DictateStep.Leave)
            advanceTimeBy(10.seconds)
            runCurrent()
            assertEquals("getippt und diktiert", before.draft.text.toString())
            scenario.recreate()
            val after = scenario.viewModel
            runCurrent()
            assertTrue(after !== before)
            assertEquals("getippt und diktiert", after.draft.text.toString())
            assertTrue(client.sent.isEmpty())
            scenario.close()
        }

    private val at = PaneAddress("laptop", "work", 1u)

    /** The pane opened, [use]d and left. */
    private fun TestScope.visit(use: (PaneViewModel) -> Unit) {
        val store = ViewModelStore()
        val phone =
            OnThePhone(
                FakePhoneSizeStore(),
                FakeMicrophone(),
                DICTATION_BYTES,
                SavedStateHandle(),
                drafts,
                FakeTalkChoice(),
            )
        val vm = PaneViewModel(client, main.dispatcher, at, phone, CoroutineScope(SupervisorJob() + main.dispatcher))
        store.put("pane", vm)
        runCurrent()
        use(vm)
        store.clear()
        runCurrent()
    }

    @Test
    fun `left with something written, the pane has it again, and only that pane`() =
        runTest(main.dispatcher) {
            visit { it.draft.edit { append("noch nicht\nfertig") } }
            assertEquals(mapOf(at to "noch nicht\nfertig"), drafts.kept.toMap())
            visit {
                assertEquals("noch nicht\nfertig", it.draft.text.toString())
                it.draft.clearText()
            }
            visit { assertEquals("", it.draft.text.toString()) }
            assertTrue(client.sent.isEmpty())
        }

    @Test
    fun `sent and left before the answer came, it is no draft any more`() =
        runTest(main.dispatcher) {
            // The screen goes while the call is under way: what follows it there never runs.
            val store = ViewModelStore()
            client.typing = { store.clear() }
            val phone =
                OnThePhone(
                    FakePhoneSizeStore(),
                    FakeMicrophone(),
                    DICTATION_BYTES,
                    SavedStateHandle(),
                    drafts,
                    FakeTalkChoice(),
                )
            val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)
            val vm = PaneViewModel(client, main.dispatcher, at, phone, leaving)
            store.put("pane", vm)
            vm.draft.edit { append("ja") }
            vm.send(enter = true)
            runCurrent()
            assertEquals(1, client.sent.size)
            assertTrue(drafts.kept.isEmpty())
        }

    @Test
    fun `a failed send leaves the draft with its pane`() =
        runTest(main.dispatcher) {
            client.typing = { throw ClientException.TooOld() }
            visit {
                it.draft.edit { append("ja") }
                it.send(enter = true)
                testScheduler.runCurrent()
            }
            assertEquals("ja", drafts.of(at))
        }

    @Test
    fun `drafts are kept across restarts, per machine, session and pane`() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        PreferencesDrafts(context).keep(at, "bleibt")
        val again = PreferencesDrafts(context)
        assertEquals("bleibt", again.of(at))
        for (other in listOf(at.copy(host = null), at.copy(session = "wor"), at.copy(pane = 11u))) {
            assertEquals("", again.of(other))
        }
        again.clear()
        assertEquals("", PreferencesDrafts(context).of(at))
    }
}
