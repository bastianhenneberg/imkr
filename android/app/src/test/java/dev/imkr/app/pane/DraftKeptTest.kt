@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.testing.viewModelScenario
import dev.imkr.app.DICTATION_BYTES
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeMicrophone
import dev.imkr.app.FakePhoneSizeStore
import dev.imkr.app.FakeWatch
import dev.imkr.app.MainDispatcherRule
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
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

    @Test
    fun `the draft survives Android ending the app, and is not sent`() =
        runTest(main.dispatcher) {
            val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)
            val microphone = FakeMicrophone()
            val at = PaneAddress(null, "work", 1u)
            val scenario =
                viewModelScenario {
                    val phone = OnThePhone(FakePhoneSizeStore(), microphone, DICTATION_BYTES, createSavedStateHandle())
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
}
