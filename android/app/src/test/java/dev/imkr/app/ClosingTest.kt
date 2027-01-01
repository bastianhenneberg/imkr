@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.imkr.app.answers.AnswersViewModel
import dev.imkr.app.pane.NotesViewModel
import dev.imkr.app.pane.OnThePhone
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.pane.PaneViewModel
import dev.imkr.app.pane.WindowsViewModel
import dev.imkr.app.questions.QuestionsViewModel
import dev.imkr.app.sessions.SessionsViewModel
import dev.imkr.app.start.Launches
import dev.imkr.app.start.NewSessionViewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import uniffi.imkr_mobile.State

/** Each screen's client holds the core's object: it is closed when the screen is gone, not before. */
class ClosingTest {
    @get:Rule val main = MainDispatcherRule()

    private val at = PaneAddress("laptop", "work", 3u)
    private val seen = MutableStateFlow<State?>(null)
    private val leaving = CoroutineScope(SupervisorJob() + main.dispatcher)
    private val launches = Launches(leaving, main.dispatcher, seen, { 0L }) {}

    /** A screen's ViewModel made by [make] with its own client, kept in a store as a screen keeps it. */
    private class Screen(
        make: (FakeClient) -> ViewModel,
    ) {
        val client = FakeClient().apply { watching = { it.updates.put(FakeWatch.TOO_OLD) } }
        val store = ViewModelStore()

        init {
            ViewModelProvider.create(store, viewModelFactory { initializer { make(client) } })[ViewModel::class]
        }
    }

    @Test
    fun `every screen closes its client once it is gone`() =
        runTest(main.dispatcher) {
            val screens =
                mapOf(
                    "sessions" to Screen { SessionsViewModel(it, main.dispatcher, FakeFoldStore(), "0.1.0", seen) },
                    "windows" to Screen { WindowsViewModel(it, main.dispatcher, at.host, at.session, seen) },
                    "notes" to Screen { NotesViewModel(it, main.dispatcher, at) },
                    "questions" to Screen { QuestionsViewModel(it, main.dispatcher, at.host, at.session) },
                    "answers" to Screen { AnswersViewModel(it, main.dispatcher, at.host, at.session) },
                    "new session" to Screen { NewSessionViewModel(it, main.dispatcher, seen, launches) { it } },
                    "pane" to
                        Screen {
                            val phone =
                                OnThePhone(
                                    FakePhoneSizeStore(),
                                    FakeMicrophone(),
                                    DICTATION_BYTES,
                                    SavedStateHandle(),
                                    FakeDrafts(),
                                    FakeTalkChoice(),
                                )
                            PaneViewModel(it, main.dispatcher, at, phone, leaving)
                        },
                )
            runCurrent()
            assertEquals(emptyList<String>(), screens.filterValues { it.client.closed }.keys.toList())
            screens.values.forEach { it.store.clear() }
            runCurrent()
            assertEquals(screens.keys.toList(), screens.filterValues { it.client.closed }.keys.toList())
        }

    private companion object {
        const val DICTATION_BYTES = 64_000
    }
}
