@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.pane

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.text.TextRange
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.imkr.app.DICTATION_BYTES
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeDrafts
import dev.imkr.app.FakeMicrophone
import dev.imkr.app.FakePhoneSizeStore
import dev.imkr.app.FakeTalkChoice
import dev.imkr.app.FakeWatch
import dev.imkr.app.MainDispatcherRule
import dev.imkr.app.core.Problem
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.ClientException
import kotlin.time.Duration.Companion.seconds

class DictationTest {
    @get:Rule val main = MainDispatcherRule()

    private val client = FakeClient().apply { dictating = { true } }
    private val microphone = FakeMicrophone()
    private val draft = TextFieldState()

    private fun TestScope.dictation(limit: Int = DICTATION_BYTES): Dictation =
        Dictation(backgroundScope, main.dispatcher, client, microphone, draft, limit).also { runCurrent() }

    private fun paneViewModel(): PaneViewModel {
        val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)
        val at = PaneAddress(null, "work", 1u)
        val phone =
            OnThePhone(
                FakePhoneSizeStore(),
                microphone,
                DICTATION_BYTES,
                SavedStateHandle(),
                FakeDrafts(),
                FakeTalkChoice(),
            )
        return PaneViewModel(client, main.dispatcher, at, phone, leaving)
    }

    /**
     * Lets what is under way finish: time moves on, background work included
     * (`advanceUntilIdle` leaves that out, and a pane's reading never idles).
     */
    private fun TestScope.settle() {
        advanceTimeBy(10.seconds)
        runCurrent()
    }

    /** Holds the microphone for a moment and lets go. */
    private fun TestScope.speak(dictation: Dictation) {
        dictation.start()
        advanceTimeBy(1.seconds)
        dictation.stop()
        settle()
    }

    @Test
    fun `the microphone shows only when the machine dictates`() =
        runTest(main.dispatcher) {
            assertTrue(dictation().state.value.offered)
            client.dictating = { false }
            assertFalse(dictation().state.value.offered)
            // An old machine, or no answer: no microphone, and pressing does nothing.
            client.dictating = { throw ClientException.Unreachable("100.64.1.2", 4658u, "no answer in time") }
            val unreachable = dictation()
            assertFalse(unreachable.state.value.offered)
            unreachable.start()
            runCurrent()
            assertEquals(0, microphone.started)
            assertEquals(DictationPhase.Idle, unreachable.state.value.phase)
        }

    @Test
    fun `held it records, let go the text lands in the field and is not sent`() =
        runTest(main.dispatcher) {
            client.spoken = { " Der Keeper soll die Pane rebasen. " }
            val dictation = dictation()
            dictation.start()
            advanceTimeBy(1.seconds)
            assertEquals(DictationPhase.Recording, dictation.state.value.phase)
            assertEquals(1, microphone.running)
            assertTrue(client.dictated.isEmpty())
            dictation.stop()
            settle()
            assertEquals(0, microphone.running)
            val (pcm, rate) = client.dictated.single()
            assertTrue(pcm.contentEquals(microphone.heard))
            assertEquals(16_000u, rate)
            assertEquals("Der Keeper soll die Pane rebasen.", draft.text.toString())
            assertEquals(DictationUi(offered = true, limitSeconds = 120, seconds = 1), dictation.state.value)
            // Nothing typed into the pane: the text waits in the field.
            assertTrue(client.sent.isEmpty())
            assertTrue(client.keyed.isEmpty())
        }

    @Test
    fun `the text goes where the cursor is, a space apart from the words around it`() =
        runTest(main.dispatcher) {
            client.spoken = { "rebase" }
            val dictation = dictation()
            draft.edit {
                append("git ; git push")
                placeCursorBeforeCharAt(4)
            }
            speak(dictation)
            assertEquals("git rebase ; git push", draft.text.toString())
            assertEquals(TextRange(10), draft.selection)
            draft.edit {
                replace(0, length, "echo")
                placeCursorBeforeCharAt(length)
            }
            client.spoken = { "hallo" }
            speak(dictation)
            assertEquals("echo hallo", draft.text.toString())
        }

    @Test
    fun `a failure at the machine is said, and nothing half goes into the field`() =
        runTest(main.dispatcher) {
            draft.edit { append("keep me") }
            client.spoken = { throw ClientException.Server(502u, "the speech-to-text service failed (502)") }
            val dictation = dictation()
            speak(dictation)
            assertEquals("keep me", draft.text.toString())
            assertEquals(Problem.Server(502, "the speech-to-text service failed (502)"), dictation.state.value.problem)
            assertEquals(DictationPhase.Idle, dictation.state.value.phase)
            // The next press starts clean.
            client.spoken = { "weiter" }
            dictation.start()
            runCurrent()
            assertNull(dictation.state.value.problem)
        }

    @Test
    fun `stopped at once, nothing is sent and the press is explained`() =
        runTest(main.dispatcher) {
            microphone.heard = ByteArray(Microphone.BYTES_PER_SECOND / 10)
            val dictation = dictation()
            speak(dictation)
            assertTrue(client.dictated.isEmpty())
            assertEquals(DictationNote.TooShort, dictation.state.value.note)
        }

    @Test
    fun `locked, it records on without the finger until stopped, then the text lands in the field`() =
        runTest(main.dispatcher) {
            client.spoken = { "run the tests" }
            val dictation = dictation()
            dictation.start()
            dictation.lock()
            assertTrue(dictation.state.value.locked)
            // Long after a hand would have let go: still recording.
            advanceTimeBy(30.seconds)
            assertEquals(DictationPhase.Recording, dictation.state.value.phase)
            assertEquals(1, microphone.running)
            assertTrue(client.dictated.isEmpty())
            dictation.stop()
            settle()
            assertEquals(0, microphone.running)
            assertEquals(1, client.dictated.size)
            assertEquals("run the tests", draft.text.toString())
            assertFalse(dictation.state.value.locked)
            assertEquals(DictationPhase.Idle, dictation.state.value.phase)
        }

    @Test
    fun `locked and cancelled, nothing goes to the machine`() =
        runTest(main.dispatcher) {
            val dictation = dictation()
            dictation.take(DictateStep.Start)
            dictation.take(DictateStep.Lock)
            advanceTimeBy(5.seconds)
            dictation.take(DictateStep.Cancel)
            settle()
            assertEquals(0, microphone.running)
            assertTrue(client.dictated.isEmpty())
            assertEquals("", draft.text.toString())
            assertEquals(DictationUi(offered = true, limitSeconds = 120, seconds = 5), dictation.state.value)
        }

    /** The screen went off mid-dictation (#1917): what was said lands in the field, not lost. */
    @Test
    fun `leaving the app ends the recording and sends what was said, a cancel after it aside`() =
        runTest(main.dispatcher) {
            client.spoken = { "bis hierher gesagt" }
            draft.edit { append("vorher") }
            val dictation = dictation()
            dictation.take(DictateStep.Start)
            dictation.take(DictateStep.Lock)
            advanceTimeBy(40.seconds)
            dictation.take(DictateStep.Leave)
            // The press is taken away as the screen goes off: it no longer drops the recording.
            dictation.take(DictateStep.Cancel)
            settle()
            assertEquals(0, microphone.running)
            assertEquals(1, client.dictated.size)
            assertEquals("vorher bis hierher gesagt", draft.text.toString())
            assertEquals(DictationPhase.Idle, dictation.state.value.phase)
            // Only into the draft: nothing is typed into the pane by itself.
            assertTrue(client.sent.isEmpty())
            assertTrue(client.keyed.isEmpty())
            // The next recording is its own: cancelled, it is dropped again.
            dictation.take(DictateStep.Start)
            advanceTimeBy(1.seconds)
            dictation.take(DictateStep.Cancel)
            settle()
            assertEquals(1, client.dictated.size)
            // Leaving with nothing recording does nothing.
            dictation.take(DictateStep.Leave)
            settle()
            assertEquals(2, microphone.started)
            assertEquals(1, client.dictated.size)
        }

    /**
     * Held, not locked, and the home button or the power key: Android cancels the press, at
     * times before the app is paused (measured on the emulator, #1917). Either way round, what
     * was said lands in the draft and is not sent.
     */
    @Test
    fun `a held recording whose press the system takes away keeps what was said`() =
        runTest(main.dispatcher) {
            client.spoken = { "bis hierher gesagt" }
            val dictation = dictation()
            val gesture = HoldGesture(lockAt = 150f, cancelAt = 200f, tapMillis = 400L)
            dictation.take(gesture.down())
            advanceTimeBy(5.seconds)
            gesture.takenAway()?.let(dictation::take)
            dictation.take(DictateStep.Leave)
            settle()
            assertEquals(0, microphone.running)
            assertEquals(1, client.dictated.size)
            assertEquals("bis hierher gesagt", draft.text.toString())
            assertEquals(DictationPhase.Idle, dictation.state.value.phase)
            assertTrue(client.sent.isEmpty())
            assertTrue(client.keyed.isEmpty())
        }

    @Test
    fun `nothing to lock when nothing records`() =
        runTest(main.dispatcher) {
            val dictation = dictation()
            dictation.lock()
            assertFalse(dictation.state.value.locked)
            speak(dictation)
            // Over: a late lock does not stick to the next recording.
            dictation.lock()
            assertFalse(dictation.state.value.locked)
        }

    @Test
    fun `a recording taken away is dropped`() =
        runTest(main.dispatcher) {
            val dictation = dictation()
            dictation.start()
            advanceTimeBy(1.seconds)
            dictation.cancel()
            settle()
            assertEquals(0, microphone.running)
            assertTrue(client.dictated.isEmpty())
            assertEquals(DictationUi(offered = true, limitSeconds = 120, seconds = 1), dictation.state.value)
        }

    @Test
    fun `at the limit it stops by itself and sends what was said`() =
        runTest(main.dispatcher) {
            val limit = 2 * Microphone.BYTES_PER_SECOND
            microphone.heard = ByteArray(5 * Microphone.BYTES_PER_SECOND)
            client.spoken = { "lang" }
            val dictation = dictation(limit)
            dictation.start()
            settle()
            assertEquals(
                limit,
                client.dictated
                    .single()
                    .first.size,
            )
            assertEquals(DictationNote.LimitReached, dictation.state.value.note)
            assertEquals(2, dictation.state.value.limitSeconds)
            assertEquals("lang", draft.text.toString())
        }

    @Test
    fun `no words heard, no microphone, no permission, each is said`() =
        runTest(main.dispatcher) {
            client.spoken = { "  " }
            val dictation = dictation()
            speak(dictation)
            assertEquals(DictationNote.NothingHeard, dictation.state.value.note)
            assertEquals("", draft.text.toString())
            microphone.failure = MicrophoneException("Another app is recording.")
            speak(dictation)
            assertEquals(Problem.Recording("Another app is recording."), dictation.state.value.problem)
            assertEquals(DictationPhase.Idle, dictation.state.value.phase)
            dictation.refused(forGood = false)
            assertEquals(DictationNote.Refused, dictation.state.value.note)
            dictation.refused(forGood = true)
            assertEquals(DictationNote.RefusedForGood, dictation.state.value.note)
        }

    @Test
    fun `a second press while the first is under way is no second recording`() =
        runTest(main.dispatcher) {
            val dictation = dictation()
            dictation.start()
            dictation.start()
            advanceTimeBy(1.seconds)
            assertEquals(1, microphone.started)
            dictation.stop()
            settle()
            assertEquals(1, client.dictated.size)
        }

    @Test
    fun `the screen gone mid-recording ends the recording, and nothing goes out`() =
        runTest(main.dispatcher) {
            client.watching = { it.updates.put(FakeWatch.TOO_OLD) }
            val store = ViewModelStore()
            val factory = viewModelFactory { initializer { paneViewModel() } }
            val vm = ViewModelProvider.create(store, factory)[PaneViewModel::class]
            backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { } }
            runCurrent()
            assertTrue(vm.state.value.dictation.offered)
            vm.dictation.start()
            advanceTimeBy(1.seconds)
            assertEquals(1, microphone.running)
            store.clear()
            settle()
            assertEquals(0, microphone.running)
            assertTrue(client.dictated.isEmpty())
        }

    @Test
    fun `a machine that does not know the phone any more unpairs it`() =
        runTest(main.dispatcher) {
            client.watching = { it.updates.put(FakeWatch.TOO_OLD) }
            client.spoken = { throw ClientException.NotPaired() }
            val vm = paneViewModel()
            backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { vm.state.collect { } }
            runCurrent()
            speak(vm.dictation)
            assertTrue(vm.state.value.unpaired)
        }
}
