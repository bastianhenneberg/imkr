package dev.imkr.app

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipe
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureRoboImage
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.imkr.app.core.Problem
import dev.imkr.app.pane.DictateStep
import dev.imkr.app.pane.DictationPhase
import dev.imkr.app.pane.DictationUi
import dev.imkr.app.pane.Notepad
import dev.imkr.app.pane.NotesActions
import dev.imkr.app.pane.NotesViewModel
import dev.imkr.app.pane.PaneActions
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.pane.PaneChange
import dev.imkr.app.pane.PaneHeading
import dev.imkr.app.pane.PaneScreen
import dev.imkr.app.pane.PaneUiState
import dev.imkr.app.pane.Typed
import dev.imkr.app.questions.BOARD
import dev.imkr.app.questions.Entry
import dev.imkr.app.questions.QuestionsActions
import dev.imkr.app.questions.QuestionsScreen
import dev.imkr.app.questions.QuestionsUiState
import dev.imkr.app.sessions.Folds
import dev.imkr.app.sessions.ListFilter
import dev.imkr.app.sessions.SessionsActions
import dev.imkr.app.sessions.SessionsBar
import dev.imkr.app.sessions.SessionsScreen
import dev.imkr.app.sessions.SessionsUiState
import dev.imkr.app.sessions.waitingAfter
import dev.imkr.app.settings.SettingsActions
import dev.imkr.app.settings.SettingsFacts
import dev.imkr.app.settings.SettingsScreen
import dev.imkr.app.start.Launch
import dev.imkr.app.start.NewSessionActions
import dev.imkr.app.start.NewSessionScreen
import dev.imkr.app.start.NewSessionUiState
import dev.imkr.app.start.Place
import dev.imkr.app.ui.ImkrTheme
import dev.imkr.app.update.Release
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneCursor
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneNote
import uniffi.imkr_mobile.PaneSpan
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.State
import java.util.TimeZone

/**
 * What the screens look like, compared with the PNGs in src/test/screenshots
 * (`-Pscreenshots=record` draws them anew). A 412 dp wide phone, upright
 * unless the test says landscape.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = PHONE)
class ScreenshotTest {
    @get:Rule val compose = createComposeRule()

    private val sessionActions = noSessionsActions

    private fun capture(
        name: String,
        content: @Composable () -> Unit,
    ) {
        compose.setContent { ImkrTheme(content) }
        compose.onRoot().captureRoboImage("src/test/screenshots/$name.png")
    }

    /** The pane at the computer's size, "Phone size" off. */
    private fun showPane(draft: TextFieldState = TextFieldState()) =
        compose.setContent {
            ImkrTheme {
                PaneScreen(
                    PaneHeading("claude in android4-design"),
                    PaneUiState(text = WIDE_PANE, phoneSize = false),
                    draft,
                    paneActions,
                )
            }
        }

    /**
     * The pane at the phone's size: Claude Code drawn for exactly the columns
     * and rows the screen says fit, as it does once the pane has that size.
     */
    private fun showPhoneSized(): PaneFit? {
        var fitted: PaneFit? = null
        compose.setContent {
            var text by remember { mutableStateOf<String?>(null) }
            val actions =
                object : PaneActions by paneActions {
                    override fun fit(fit: PaneFit) {
                        fitted = fit
                        text = claudeAt(fit)
                    }
                }
            ImkrTheme {
                val state = PaneUiState(text = text.orEmpty())
                PaneScreen(PaneHeading("claude in android-handygroesse"), state, TextFieldState(), actions)
            }
        }
        compose.waitForIdle()
        return fitted
    }

    /**
     * A shell at the phone's size, as imkr sends it: the rows as the terminal
     * shows them at the columns the screen fits, its prompt wrapped onto a
     * second row, and its cursor after it.
     */
    private fun showShellPhoneSized(): PaneFit? {
        var fitted: PaneFit? = null
        compose.setContent {
            var screen by remember { mutableStateOf<Pair<String, PaneCursor>?>(null) }
            val actions =
                object : PaneActions by paneActions {
                    override fun fit(fit: PaneFit) {
                        fitted = fit
                        screen = shellAt(fit.cols.toInt())
                    }
                }
            ImkrTheme {
                val state = PaneUiState(text = screen?.first.orEmpty(), cursor = screen?.second)
                PaneScreen(PaneHeading("zsh in imkr"), state, TextFieldState(), actions)
            }
        }
        compose.waitForIdle()
        return fitted
    }

    private fun sessions(
        name: String,
        folds: Map<String, Boolean>,
        state: State = STATE,
    ) = capture(name) {
        val bar = SessionsBar("codingmachine", "Pixel 9")
        SessionsScreen(bar, SessionsUiState.Shown(state, folds = folds), sessionActions)
    }

    @Test
    fun `the settings, unpairing set apart`() =
        capture("settings") {
            val actions =
                object : SettingsActions {
                    override fun back() = Unit

                    override fun notices() = Unit

                    override fun answers(on: Boolean) = Unit

                    override fun unpair() = Unit
                }
            val facts = SettingsFacts("codingmachine", "Pixel 9", notifying = true, answers = true, "0.21.165")
            SettingsScreen(facts, actions)
        }

    @Test
    fun `sessions as they start`() = sessions("sessions_start", emptyMap())

    @Test
    fun `sessions, two marked for later at the computer`() =
        capture("sessions_later") {
            val bar = SessionsBar("codingmachine", "Pixel 9")
            SessionsScreen(bar, SessionsUiState.Shown(STATE.markedLater("imkr").markedLater("site")), sessionActions)
        }

    /** The long press's menu over the list: a window of its own, so the whole screen is captured. */
    @Test
    @OptIn(ExperimentalRoborazziApi::class)
    fun `a long press on a session offers to mark it`() {
        compose.setContent {
            ImkrTheme {
                SessionsScreen(SessionsBar("codingmachine", "Pixel 9"), SessionsUiState.Shown(STATE), sessionActions)
            }
        }
        // Long-pressed as a screen reader does: no touch, so no ripple. The platform ripple runs in real time,
        // not on the test's clock, and was caught at a different step from run to run; not even a second's
        // sleep settled it every time. The touch gesture itself is tested in SessionsScreenTest.
        compose
            .onNode(hasText("android4-design") and hasClickAction())
            .performSemanticsAction(SemanticsActions.OnLongClick)
        compose.waitForIdle()
        captureScreenRoboImage("src/test/screenshots/sessions_later_menu.png")
    }

    /**
     * The pane with its notepad over it, the notes as [client] keeps them;
     * [then] taps on the sheet before the whole screen is captured.
     */
    @OptIn(ExperimentalRoborazziApi::class, ExperimentalCoroutinesApi::class)
    private fun notepad(
        name: String,
        client: FakeClient,
        then: () -> Unit = {},
    ) {
        val notes = NotesViewModel(client, UnconfinedTestDispatcher(), PaneAddress(null, "android4-design", 0u))
        compose.setContent {
            ImkrTheme {
                val state by notes.state.collectAsStateWithLifecycle()
                val heading = PaneHeading("claude in android4-design", notes = state.open ?: 0)
                PaneScreen(heading, PaneUiState(text = WIDE_PANE, phoneSize = false), TextFieldState(), paneActions)
                val actions =
                    object : NotesActions {
                        override fun add() = notes.add()

                        override fun send(index: Int) = notes.send(index)

                        override fun remove(index: Int) = notes.remove(index)

                        override fun close() = Unit
                    }
                Notepad(state, notes.draft, actions)
            }
        }
        compose.waitForIdle()
        then()
        compose.waitForIdle()
        captureScreenRoboImage("src/test/screenshots/$name.png")
    }

    private fun withNotes() =
        FakeClient().apply {
            notes += PaneNote("Run the screenshot tests again once the icons are in", false)
            notes += PaneNote("Check the landscape layout of the notepad", false)
            notes += PaneNote("Look at the old idea about folds", true)
        }

    @Test
    fun `the notepad, empty`() = notepad("notepad_empty", FakeClient())

    @Test
    fun `the notepad with notes, one handed over before`() = notepad("notepad_notes", withNotes())

    @Test
    fun `a note handed to the agent from the notepad`() =
        notepad("notepad_handed", withNotes()) {
            compose.onAllNodesWithContentDescription("Hand to the agent")[0].performClick()
        }

    @Test
    fun `sessions all open`() = sessions("sessions_open", mapOf("closed:codingmachine" to true, "off:desktop" to true))

    @Test
    @Config(qualifiers = NARROW)
    fun `sessions all open on a narrow phone`() =
        sessions("sessions_open_narrow", mapOf("closed:codingmachine" to true, "off:desktop" to true))

    @Test
    fun `an open keeper with its bees, a gap, the next session`() =
        sessions("sessions_gap", mapOf("machine:laptop" to false), KEEPER_THEN_SESSION)

    @Test
    fun `every session shut, close as before`() =
        sessions(
            "sessions_gap_shut",
            KEEPER_THEN_SESSION.machines.flatMap { it.sessions }.associate { Folds.session(it).first to false },
            KEEPER_THEN_SESSION,
        )

    @Test
    fun `the keeper shut and web close under it, site open and notes apart`() =
        sessions(
            "sessions_gap_mixed",
            mapOf(Folds.session(KEEPER_THEN_SESSION.machines[0].sessions[0]).first to false),
            KEEPER_THEN_SESSION,
        )

    @Test
    fun `sessions all shut`() =
        sessions(
            "sessions_shut",
            mapOf("machine:codingmachine" to false, "machine:laptop" to false, "machine:kiserver" to false),
        )

    @Test
    @Config(qualifiers = LANDSCAPE)
    fun `sessions in landscape`() = sessions("sessions_landscape", mapOf("closed:codingmachine" to true))

    /** The list of [WAITING_STATE] (or of [state]), "Needs me" [on] or off. */
    private fun needsMe(
        name: String,
        on: Boolean,
        state: State = WAITING_STATE,
        machine: String? = null,
    ) = capture(name) {
        val bar = SessionsBar("codingmachine", "Pixel 9")
        val shown = SessionsUiState.Shown(state, filter = ListFilter(needsMe = on, machine = machine))
        SessionsScreen(bar, shown, sessionActions)
    }

    @Test
    fun `needs me off, the chip counts what waits`() = needsMe("needs_me_off", on = false)

    @Test
    fun `needs me on, only what waits with its machine and windows`() = needsMe("needs_me_on", on = true)

    @Test
    fun `needs me on and nothing waits`() = needsMe("needs_me_empty", on = true, state = NOTHING_WAITS)

    @Test
    fun `needs me on laptop only`() = needsMe("needs_me_laptop", on = true, machine = "laptop")

    @Test
    fun `laptop only, needs me off`() = needsMe("machine_laptop", on = false, machine = "laptop")

    @Test
    @Config(qualifiers = NARROW)
    fun `needs me off on a narrow phone`() = needsMe("needs_me_off_narrow", on = false)

    @Test
    @Config(qualifiers = NARROW)
    fun `needs me on on a narrow phone`() = needsMe("needs_me_on_narrow", on = true)

    @Test
    @Config(qualifiers = NARROW)
    fun `nothing waits, narrow`() = needsMe("needs_me_empty_narrow", on = true, state = NOTHING_WAITS)

    /** A pane of android4-review, the other sessions of [WAITING_STATE] that wait counted in its bar. */
    private fun waitingPane(name: String) =
        capture(name) {
            val heading =
                PaneHeading(
                    "codex in android4-review",
                    WAITING_STATE.machines[0].sessions.first { it.name == "android4-review" },
                    waiting = waitingAfter(WAITING_STATE, null, "android4-review"),
                )
            PaneScreen(heading, PaneUiState(text = WIDE_PANE, phoneSize = false), TextFieldState(), paneActions)
        }

    @Test
    fun `a pane counts the sessions that wait elsewhere`() = waitingPane("pane_waiting")

    @Test
    @Config(qualifiers = NARROW)
    fun `a pane counts the sessions that wait elsewhere on a narrow phone`() = waitingPane("pane_waiting_narrow")

    private val questionActions =
        object : QuestionsActions {
            override fun refresh() = Unit

            override fun open(entry: Entry) = Unit

            override fun close() = Unit

            override fun recommend() = Unit

            override fun answer() = Unit

            override fun back() = Unit
        }

    /** A keeper's board, [opened] in its dialog, the whole screen with the dialog's window. Times in UTC. */
    @OptIn(ExperimentalRoborazziApi::class)
    private fun questions(
        name: String,
        opened: Entry?,
        draft: String = "",
    ) {
        val zone = TimeZone.getDefault()
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"))
        try {
            compose.setContent {
                ImkrTheme {
                    val state = QuestionsUiState(board = BOARD, opened = opened)
                    QuestionsScreen("keeper", state, TextFieldState(draft), questionActions)
                }
            }
            compose.waitForIdle()
            captureScreenRoboImage("src/test/screenshots/$name.png")
        } finally {
            TimeZone.setDefault(zone)
        }
    }

    @Test
    fun `a keeper's board, one row each`() = questions("questions_list", opened = null)

    @Test
    fun `an open question whole, an answer typed`() =
        questions("questions_dialog", Entry.Question(3u), draft = "Keep it until Friday,\nthen delete it.")

    @Test
    fun `an answered question, from the phone`() = questions("questions_answered", Entry.Question(1u))

    /** A keeper and its bees down to depth 3, each with an agent, in the tree as [folds] leave it. */
    private fun deep(
        name: String,
        folds: Map<String, Boolean>,
    ) = capture(name) {
        val bar = SessionsBar("codingmachine", "Pixel 9")
        SessionsScreen(bar, SessionsUiState.Shown(DEEP, folds = folds), sessionActions)
    }

    @Test
    fun `depth 0 to 3, all open`() = deep("tree_open", emptyMap())

    @Test
    fun `depth 0 to 3, the first bee shut`() = deep("tree_bee_shut", mapOf("session::bee" to false))

    @Test
    fun `depth 0 to 3, the deepest bee shut`() = deep("tree_deepest_shut", mapOf("session::bee3" to false))

    /** Bug #1804: a bee whose turn is over but whose tests still run is no green done one. */
    @Test
    fun `a bee waiting for a job in the background`() =
        capture("tree_background") {
            val bar = SessionsBar("codingmachine", "Pixel 9")
            SessionsScreen(bar, SessionsUiState.Shown(IN_BACKGROUND, folds = emptyMap()), sessionActions)
        }

    @Test
    fun `depth 0 to 3, the keeper shut`() = deep("tree_keeper_shut", mapOf("session::keeper" to false))

    /** [BUSY] with its keeper, dotfiles (two windows at work) and laptop shut. */
    private fun busyShut(name: String) =
        busy(name, mapOf("session::imkr" to false, "session::dotfiles" to false, "machine:laptop" to false))

    @Test
    fun `a shut keeper and a shut machine say what works and waits under them`() = busyShut("shut_busy")

    @Test
    @Config(qualifiers = NARROW)
    fun `a shut keeper and a shut machine, narrow`() = busyShut("shut_busy_narrow")

    /** [BUSY] as [folds] leave it. */
    private fun busy(
        name: String,
        folds: Map<String, Boolean>,
    ) = capture(name) {
        val bar = SessionsBar("codingmachine", "Pixel 9")
        SessionsScreen(bar, SessionsUiState.Shown(BUSY, folds = folds), sessionActions)
    }

    /**
     * Every bee of [BUSY] shut: only windows-port has a bee of its own, and
     * only it says what goes on under it; the others keep their own dots.
     */
    @Test
    fun `a shut bee says what its own bee does`() =
        busy(
            "shut_bee",
            BUSY.machines[0]
                .sessions
                .filter { it.depth > 0u }
                .associate { "session::${it.name}" to false },
        )

    @Test
    fun `shut machines say what goes on on each`() =
        busy("shut_machines", mapOf("machine:codingmachine" to false, "machine:laptop" to false))

    @Test
    fun `a 220 column pane is read at its size, its left part in view`() {
        assertEquals(220, WIDE_PANE.lines().maxOf { it.codePointCount(0, it.length) })
        showPane()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_wide.png")
    }

    @Test
    fun `a drag moves the pane sideways`() {
        showPane()
        compose.onNode(hasText("Welcome to Claude Code", substring = true)).performTouchInput {
            swipe(Offset(width * 0.9f, height * 0.5f), Offset(width * 0.1f, height * 0.5f))
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_moved.png")
    }

    @Test
    fun `a double tap shows the pane's whole width`() {
        showPane()
        compose.onNode(hasText("Welcome to Claude Code", substring = true)).performTouchInput { doubleClick() }
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_overview.png")
    }

    @Test
    fun `a long draft scrolls in its field, the pane keeps its room`() {
        showPane(draft = TextFieldState(List(12) { "echo line $it of a long draft" }.joinToString("\n")))
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_long_draft.png")
    }

    @Test
    fun `a draft of two lines keeps the keyboard symbol and the send arrow clear of the corners`() {
        showPane(draft = TextFieldState("echo the keeper should rebase the pane now and push it"))
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_two_lines.png")
    }

    @Test
    fun `typing straight into the pane, the field says so`() {
        showPane()
        // Switched as a screen reader does: no tap, so no ripple caught at some point of it.
        compose
            .onNodeWithContentDescription("Type straight into the pane")
            .performSemanticsAction(SemanticsActions.OnClick)
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_direct.png")
    }

    /** The zsh pane of [SPLIT]'s window 1, with its session's windows and, if [layout], its window's layout over it. */
    private fun showSplit(layout: Boolean = true) =
        compose.setContent {
            ImkrTheme {
                PaneScreen(
                    PaneHeading("zsh in android-fenster", SPLIT, 1u, layout),
                    PaneUiState(text = "$ cargo test\ntest result: ok. 753 passed\n$ ", phoneSize = true),
                    TextFieldState(),
                    paneActions,
                )
            }
        }

    @Test
    fun `a pane with its windows as tabs and its window's layout`() {
        showSplit()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_windows.png")
    }

    @Test
    fun `the window's layout folded away, its switch in the bar`() {
        showSplit(layout = false)
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_windows_folded.png")
    }

    @Test
    @Config(qualifiers = LANDSCAPE)
    fun `in landscape the tabs and the layout share a row`() {
        showSplit()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_windows_landscape.png")
    }

    /**
     * A small phone, 360 dp wide: the key bar, Clear last, as far as it fits, faded out at
     * the right edge where more keys lie; the rest scrolls into view.
     */
    @Test
    @Config(qualifiers = NARROW)
    fun `a pane on a narrow phone`() {
        showPane()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_narrow.png")
    }

    /** The same bar scrolled to its end: nothing lies beyond Clear, so the right edge does not fade. */
    @Test
    @Config(qualifiers = NARROW)
    fun `the key bar scrolled to its end on a narrow phone`() {
        showPane()
        compose.onNodeWithContentDescription("Clear").performScrollTo()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_narrow_end.png")
    }

    @Test
    @Config(qualifiers = LANDSCAPE)
    fun `a pane in landscape`() {
        showPane()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_landscape.png")
    }

    /** Claude Code's looks as the core resolves them: its orange, dim hints, a highlighted choice. */
    @Test
    fun `a pane in its colours`() {
        val text =
            listOf(
                "╭─── Claude Code ───╮",
                "│ ✻ Welcome back!   │",
                "╰───────────────────╯",
                "",
                "● Bash(cargo test)",
                "  ⎿  test result: ok. 661 passed",
                "",
                "✶ Compiling… (esc to interrupt)",
                "❯ Yes, and don't ask again",
                "  ⏵⏵ accept edits on (shift+tab to cycle)",
            ).joinToString("\n")

        /** Chars [from] to [to] of [line], to its end without [to]. */
        fun at(
            line: Int,
            from: Int,
            to: Int = text.lines()[line].length,
        ): Pair<UInt, UInt> {
            val start = text.lines().take(line).sumOf { it.length + 1 } + from
            return start.toUInt() to (start + to - from).toUInt()
        }
        val orange = 0xFFD77757u
        val dim = 0xFF8F939Au

        fun span(
            range: Pair<UInt, UInt>,
            color: UInt? = null,
            background: UInt? = null,
            bold: Boolean = false,
        ) = PaneSpan(range.first, range.second, color, background, bold, italic = false, underline = false)
        val spans =
            listOf(
                span(at(0, 0), orange),
                span(at(1, 0, 2), orange),
                span(at(1, 2, 4), orange, bold = true),
                span(at(1, 19), orange),
                span(at(2, 0), orange),
                span(at(4, 0, 1), 0xFF98C379u),
                span(at(4, 2, 6), bold = true),
                span(at(5, 2), dim),
                span(at(7, 0, 12), orange),
                span(at(7, 12), dim),
                span(at(8, 0), 0xFF1E2127u, 0xFF61AFEFu),
                span(at(9, 2), 0xFFC678DDu),
            )
        compose.setContent {
            ImkrTheme {
                val state = PaneUiState(text = text, spans = spans)
                PaneScreen(PaneHeading("claude in work"), state, TextFieldState(), paneActions)
            }
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_colours.png")
    }

    /**
     * mobile/look/look.txt's wide chars, which the iPhone app draws too: CJK and
     * emoji in two columns, symbols no bundled font has in one, each line's | in
     * column 19.
     */
    @Test
    fun `wide chars stand in their columns`() {
        val state =
            PaneUiState(
                text = LookFixture.screens.getValue("wide-chars"),
                cells = LookFixture.cells("wide-chars"),
            )
        compose.setContent {
            ImkrTheme { PaneScreen(PaneHeading("claude in work"), state, TextFieldState(), paneActions) }
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_wide_chars.png")
    }

    /** A shell pane with the microphone in its input, dictation as [dictation] says, [draft] in the field. */
    private fun dictating(
        name: String,
        dictation: DictationUi,
        draft: String = "",
    ) = capture(name) {
        val text = listOf("$ git status", "On branch diktieren", "nothing to commit", "$ ").joinToString("\n")
        val state = PaneUiState(text = text, dictation = dictation)
        PaneScreen(PaneHeading("zsh in work"), state, TextFieldState(draft), paneActions)
    }

    private val offered = DictationUi(offered = true, limitSeconds = 120)

    private companion object {
        const val FAILED_SERVICE = "the speech-to-text service at 127.0.0.1:8092 failed (502): CUDA out of memory"
    }

    @Test
    fun `the microphone sits before the send arrow when the machine dictates`() = dictating("dictate_offered", offered)

    @Test
    fun `held, the microphone records and the line says so`() =
        dictating("dictate_recording", offered.copy(phase = DictationPhase.Recording))

    @Test
    fun `locked, a shut lock shows, the microphone is a stop button with a cancel beside it`() =
        dictating("dictate_locked", offered.copy(phase = DictationPhase.Recording, locked = true, seconds = 12))

    @Test
    fun `locked over two lines of text, cancel, stop and send stay inside the field`() =
        dictating(
            "dictate_locked_two_lines",
            offered.copy(phase = DictationPhase.Recording, locked = true, seconds = 12),
            draft = "Der Keeper soll die Pane rebasen.",
        )

    @Test
    fun `let go, the text waits in the field`() =
        dictating("dictate_text", offered, draft = "Der Keeper soll die Pane rebasen und den Commit pushen.")

    @Test
    fun `a failing service is said over the input`() =
        dictating(
            "dictate_failed",
            offered.copy(
                problem = Problem.Server(502, FAILED_SERVICE),
            ),
        )

    @Test
    fun `without a service there is no microphone`() = dictating("dictate_none", DictationUi())

    @Test
    fun `with phone size the pane is as wide as the phone, at a readable size`() {
        val fit = showPhoneSized()
        // 412 dp at 12 sp monospace: about 57 columns.
        assertTrue("$fit", fit != null && fit.cols.toInt() in 50..64)
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_phone_size.png")
    }

    @Test
    fun `a shell at the phone's size wraps as its terminal does, the cursor after what is typed`() {
        val fit = showShellPhoneSized()
        // 54 columns between the margins: the prompt (52) fits, a long command after it goes on in the next row.
        assertTrue("$fit", fit != null && fit.cols.toInt() in SHELL_PROMPT.length..<SHELL_PROMPT.length * 2)
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_shell_phone.png")
    }

    @Test
    @Config(qualifiers = NARROW)
    fun `a shell at a narrow phone's size wraps its prompt as its terminal does`() {
        val fit = showShellPhoneSized()
        // Fewer columns than the prompt is long: it takes two rows, the cursor in view.
        assertTrue("$fit", fit != null && fit.cols.toInt() < SHELL_PROMPT.length)
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_shell_phone_narrow.png")
    }

    /**
     * Ctrl-L in a shell at the phone's size (#1828): the old rows went into
     * the history, the prompt is the screen's top row. As in a terminal it
     * is at the top of an empty screen, not right under the old rows.
     */
    @Test
    fun `a shell after ctrl-l shows its prompt at the top of an empty screen`() {
        compose.setContent {
            var state by remember { mutableStateOf(PaneUiState(text = "")) }
            val actions =
                object : PaneActions by paneActions {
                    override fun fit(fit: PaneFit) {
                        state = clearedAt(fit.cols.toInt())
                    }
                }
            ImkrTheme { PaneScreen(PaneHeading("zsh in imkr"), state, TextFieldState(), actions) }
        }
        compose.waitForIdle()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_shell_phone_cleared.png")
    }

    /**
     * "Phone size" off, a shell at the computer's 302 columns with a long
     * command typed: at the bottom line the view moved right to the cursor.
     */
    @Test
    fun `a shell at the computer's width shows where its cursor is`() {
        val (text, cursor) = shellAt(WIDE_SHELL)
        compose.setContent {
            ImkrTheme {
                val state = PaneUiState(text = text, cursor = cursor, phoneSize = false)
                PaneScreen(PaneHeading("zsh in imkr"), state, TextFieldState(), paneActions)
            }
        }
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_shell_wide_cursor.png")
    }

    @Test
    @Config(qualifiers = LANDSCAPE)
    fun `with phone size turned, the pane is wider and lower`() {
        val fit = showPhoneSized()
        assertTrue("$fit", fit != null && fit.cols.toInt() > 100 && fit.rows.toInt() < 20)
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_phone_size_landscape.png")
    }

    @Test
    fun `a new session, its machine, agent and folder chosen`() =
        capture("start_form") {
            val machines = listOf(Place(null, "codingmachine"), Place("laptop", "laptop"), Place("desktop", "desktop"))
            val state = NewSessionUiState(machines, "laptop", "~/Development", listOf("api", "imkr", "site"))
            NewSessionScreen(state, TextFieldState(), TextFieldState("Look at the failing test"), startActions)
        }

    @Test
    @OptIn(ExperimentalRoborazziApi::class)
    fun `the pane's menu splits and closes`() {
        showSplit(layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
        captureScreenRoboImage("src/test/screenshots/pane_menu.png")
    }

    /** Asked with the session's name: its last window closes the session, the agent in it named. */
    @Test
    @OptIn(ExperimentalRoborazziApi::class)
    fun `closing the last window asks to close the session`() {
        val alone = SPLIT.copy(panes = SPLIT.panes.filter { it.window.toInt() == 1 })
        compose.setContent {
            ImkrTheme {
                PaneScreen(
                    PaneHeading("zsh in android-fenster", alone, 1u),
                    PaneUiState(text = "$ "),
                    TextFieldState(),
                    paneActions,
                )
            }
        }
        compose.onNodeWithContentDescription("Windows and panes").performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithText("Close window…").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
        captureScreenRoboImage("src/test/screenshots/pane_close_last.png")
    }

    @Test
    @OptIn(ExperimentalRoborazziApi::class)
    fun `closing a session asks by its name`() {
        compose.setContent {
            ImkrTheme {
                SessionsScreen(SessionsBar("codingmachine", "Pixel 9"), SessionsUiState.Shown(STATE), sessionActions)
            }
        }
        compose
            .onNode(hasText("android4-design") and hasClickAction())
            .performSemanticsAction(SemanticsActions.OnLongClick)
        compose.onNodeWithText("Close session…").performSemanticsAction(SemanticsActions.OnClick)
        compose.waitForIdle()
        captureScreenRoboImage("src/test/screenshots/sessions_close.png")
    }

    private val startActions =
        object : NewSessionActions {
            override fun back() = Unit

            override fun choose(host: String?) = Unit

            override fun into(folder: String) = Unit

            override fun up() = Unit

            override fun home() = Unit

            override fun starts(starts: SessionStarts) = Unit

            override fun start() = Unit
        }
}

/** A pane's actions that do nothing: the screens are only looked at. */
internal val paneActions =
    object : PaneActions {
        override fun answers() = Unit

        override fun change(change: PaneChange) = Unit

        override fun send(enter: Boolean) = Unit

        override fun key(key: PaneKey) = Unit

        override fun direct(typed: List<Typed>) = Unit

        override fun back() = Unit

        override fun fit(fit: PaneFit) = Unit

        override fun wheel(lines: Int) = Unit

        override fun toEnd() = Unit

        override fun phoneSize(on: Boolean) = Unit

        override fun talk(on: Boolean) = Unit

        override fun showLayout(on: Boolean) = Unit

        override fun switchTo(pane: Pane) = Unit

        override fun dictate(step: DictateStep) = Unit

        override fun notes() = Unit

        override fun nextWaiting() = Unit
    }

internal const val PHONE = "w412dp-h915dp-xxhdpi"
private const val LANDSCAPE = "w915dp-h412dp-land-xxhdpi"
private const val NARROW = "w360dp-h780dp-xxhdpi"

/** A line of code in the screen of a pane. */
private val ARRANGE =
    listOf(
        "fn arrange(machine: &str, listed: Vec<Listed>) -> Vec<Machine>",
        "{ /* keepers first, bees under them, closed apart */ }",
    ).joinToString(" ")

/** A Claude Code screen as it draws itself in a pane of [fit]'s columns and rows. */
internal fun claudeAt(fit: PaneFit): String {
    val cols = fit.cols.toInt()
    val inner = cols - 2
    val said =
        "● I read the briefing: the pane takes the phone's size while the phone shows it, " +
            "and gets the computer's back when the phone leaves or its lease runs out."
    val top =
        listOf(
            "╭" + "─".repeat(inner) + "╮",
            "│ ✻ Welcome to Claude Code!".padEnd(inner + 1) + "│",
            "│   cwd: ~/Development/imkr".padEnd(inner + 1) + "│",
            "╰" + "─".repeat(inner) + "╯",
            "",
            "> Read your briefing and work through it",
            "",
        ) + wrapped(said, cols, "  ") +
            listOf("", "● Bash(cargo test --workspace --locked)", "  ⎿  test result: ok. 661 passed; 0 failed", "")
    val bottom =
        listOf(
            "✶ Compiling… (2m 14s · esc to interrupt)",
            "",
            "─".repeat(cols),
            "> ",
            "─".repeat(cols),
            "  ⏵⏵ bypass permissions on",
        )
    val blank = List((fit.rows.toInt() - top.size - bottom.size).coerceAtLeast(0)) { "" }
    return (top + blank + bottom).joinToString("\n") { it.take(cols) }
}

/** Bastian's oh-my-posh prompt in a repository on main: 51 columns, ending in a blank. */
private const val SHELL_PROMPT =
    "\uF303 codingmachine@codingmachine ~/..\uE5FE../imkr \uE725 main \uF105 "

/** The computer's width of the pane the shell runs in. */
private const val WIDE_SHELL = 302

/**
 * A zsh session as a terminal of [cols] columns shows it, row by row, a
 * long line wrapped where the columns end, and the cursor after the last
 * prompt with what was typed there: on the prompt's blank, past the text.
 */
private fun shellAt(cols: Int): Pair<String, PaneCursor> {
    val typed = "echo das-ist-ein-langer-befehl-der-ueber-die-zeile-hinaus-geht"
    val lines =
        listOf(
            SHELL_PROMPT + "ls -la",
            "total 3171440",
            "drwxr-xr-x 1 root root    197696 Dec 10 19:04 .",
            "-rwxr-xr-x 1 root root     30912 Nov 10 22:00 appstreamcli-compose",
            "-rwxr-xr-x 1 root root     84624 Nov 22 23:34 at-spi2-registryd",
            SHELL_PROMPT + "git status",
            "On branch main",
            "nothing to commit (create/copy files and use \"git add\" to track)",
            SHELL_PROMPT + typed,
            typed.removePrefix("echo "),
            SHELL_PROMPT + "printf '%s ' {1..40}; echo",
            (1..40).joinToString(" "),
            SHELL_PROMPT + typed,
        )
    val rows = lines.flatMap { line -> line.chunked(cols).ifEmpty { listOf("") } }.map { it.trimEnd() }
    val text = rows.joinToString("\n")
    val last = (SHELL_PROMPT + typed).length % cols
    val cursor = PaneCursor(text.length.toUInt(), (last - rows.last().length).coerceAtLeast(0).toUInt())
    return text to cursor
}

/**
 * [shellAt] after Ctrl-L, as imkr sends it: its rows the history, then the
 * screen ([PaneUiState.screenTop]) with the prompt alone on its top row, the
 * cursor on the prompt's blank.
 */
private fun clearedAt(cols: Int): PaneUiState {
    val (old, _) = shellAt(cols)
    val prompt = SHELL_PROMPT.trimEnd()
    val text = old + "\n" + prompt
    return PaneUiState(
        text = text,
        cursor = PaneCursor(text.length.toUInt(), (SHELL_PROMPT.length - prompt.length).toUInt()),
        screenTop = old.lines().size,
    )
}

/** [text] broken into lines of at most [cols], the ones after the first indented by [indent]. */
private fun wrapped(
    text: String,
    cols: Int,
    indent: String,
): List<String> =
    text.split(" ").fold(listOf("")) { lines, word ->
        val last = lines.last()
        val joined = if (last.isEmpty() || last == indent) last + word else "$last $word"
        if (joined.length <= cols) lines.dropLast(1) + joined else lines + (indent + word)
    }

/** A Claude Code screen in a pane 220 columns wide, with a prompt's Nerd Font icons. */
private val WIDE_PANE: String =
    buildList {
        val inner = 218
        add("╭" + "─".repeat(inner) + "╮")
        add("│ ✻ Welcome to Claude Code!".padEnd(inner + 1) + "│")
        add("│   cwd: /home/codingmachine/Development/.worktrees/imkr/android4-design".padEnd(inner + 1) + "│")
        add("╰" + "─".repeat(inner) + "╯")
        add("")
        val briefing = "~/.local/state/imkr/keeper/imkr/briefings/android4-design.md"
        add("> Read your briefing and work through it (task #11247): $briefing")
        add("")
        add(
            "● I read the briefing: the session list like imkr's sidebar, the glyphs with a bundled symbols font, " +
                "and the pane view fitted to the phone's width.",
        )
        add("  ⎿  Read android/app/src/main/java/dev/imkr/app/sessions/SessionsScreen.kt (251 lines)")
        add("  ⎿  Read src/sidebar.rs (1288 lines)")
        add("")
        for (n in 1..18) {
            val number = (n * 7).toString().padStart(3)
            add("  $number  ${ARRANGE.padEnd(150)}// line $n of the diff, wide enough for the pane")
        }
        add("")
        add("● Bash(cargo test -p imkr-mobile --locked)")
        add("  ⎿  test result: ok. 27 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.41s")
        add("")
        add("✶ Compiling… (2m 14s · ↓ 3.1k tokens · esc to interrupt)")
        add("")
        add("─".repeat(220))
        add("> ")
        add("─".repeat(220))
        val prompt = "\uF07B imkr on \uE0A0 android4-design [!] via \uE7A8 v1.100"
        add("  $prompt  ⏵⏵ bypass permissions on (shift+tab to cycle)")
    }.joinToString("\n") { it.take(220) }

/** A keeper with two panes, its bee, that bee's bee and its bee (depth 0 to 3), and another session. */
private val DEEP =
    State(
        machine = "codingmachine",
        version = "0.21.159",
        device = null,
        machines =
            listOf(
                Machine(
                    host = null,
                    name = "codingmachine",
                    problem = null,
                    sessions =
                        listOf(
                            session(
                                "keeper",
                                pane(0, "claude", 1, "imkr").doing(AgentState.WORKING, 40, "Orchestrating"),
                                pane(1, "zsh", 2, "imkr"),
                            ).copy(keeper = true),
                            session("bee", pane(2, "claude", 1, "bee").doing(AgentState.BLOCKED, 90)).copy(depth = 1u),
                            session("bee2", pane(3, "codex", 1, "bee2").doing(AgentState.IDLE, 600)).copy(depth = 2u),
                            session("bee3", pane(4, "claude", 1, "bee3").doing(AgentState.DONE, 20)).copy(depth = 3u),
                            session("other", pane(5, "zsh", 1, "other")),
                        ),
                    closed = emptyList(),
                ),
            ),
    )

/** A bee of the keeper at [depth], its one claude in [state]. */
private fun bee(
    name: String,
    state: AgentState,
    depth: Int = 1,
) = session(name, pane(0, "claude", 1, name).doing(state, 60)).copy(depth = depth.toUByte())

/**
 * A keeper with eight bees, one of them with a bee of its own that asks
 * (depth 2): two wait, four work, one is done, one failed, one is idle. A
 * session of its own with an agent working in each of its two windows,
 * and laptop with one agent working and one waiting.
 */
private val BUSY =
    State(
        machine = "codingmachine",
        version = "0.21.183",
        device = null,
        machines =
            listOf(
                Machine(
                    host = null,
                    name = "codingmachine",
                    problem = null,
                    sessions =
                        listOf(
                            session(
                                "imkr",
                                pane(0, "claude", 1, "imkr").doing(AgentState.WORKING, 40, "Orchestrating"),
                            ).copy(keeper = true),
                            bee("app-eingeklappt", AgentState.WORKING),
                            bee("app-springen", AgentState.BLOCKED),
                            bee("tls-pinning", AgentState.WORKING),
                            bee("docs-phone", AgentState.DONE),
                            bee("push-retry", AgentState.WORKING),
                            bee("sidebar-tabs", AgentState.FAILED),
                            bee("review-bees", AgentState.IDLE),
                            bee("windows-port", AgentState.WORKING),
                            bee("windows-pty", AgentState.BLOCKED, depth = 2).copy(keeper = true, questions = 1u),
                            session(
                                "dotfiles",
                                pane(1, "claude", 1, "dotfiles").doing(AgentState.WORKING, 20),
                                pane(2, "codex", 2, "dotfiles").doing(AgentState.WORKING, 50),
                            ),
                        ),
                    closed = emptyList(),
                ),
                Machine(
                    host = "laptop",
                    name = "laptop",
                    problem = null,
                    sessions =
                        listOf(
                            session("site", pane(4, "claude", 1, "site").doing(AgentState.WORKING, 30))
                                .copy(host = "laptop"),
                            session("notes", pane(5, "codex", 2, "notes").doing(AgentState.BLOCKED, 9))
                                .copy(host = "laptop", questions = 2u, keeper = true),
                        ),
                    closed = emptyList(),
                ),
            ),
    )

/** [DEEP] with its deepest bee waiting for a job in the background instead of done. */
private val IN_BACKGROUND =
    DEEP.copy(
        machines =
            DEEP.machines.map { machine ->
                machine.copy(
                    sessions =
                        machine.sessions.map {
                            if (it.name == "bee3") {
                                val waits = pane(4, "claude", 1, "bee3").doing(AgentState.BACKGROUND, 20)
                                session("bee3", waits).copy(depth = 3u)
                            } else {
                                it
                            }
                        },
                )
            },
    )

/** The session list's actions that do nothing. */
internal val noSessionsActions =
    object : SessionsActions {
        override fun answers(
            host: String?,
            session: String,
        ) = Unit

        override fun openLaunch(launch: Launch) = Unit

        override fun dropLaunch(launch: Launch) = Unit

        override fun close(session: Session) = Unit

        override fun newSession() = Unit

        override fun refresh() = Unit

        override fun open(
            at: PaneAddress,
            label: String,
        ) = Unit

        override fun fold(
            key: String,
            open: Boolean,
        ) = Unit

        override fun questions(
            host: String?,
            session: String,
        ) = Unit

        override fun settings(device: String) = Unit

        override fun update(release: Release) = Unit

        override fun cancelUpdate() = Unit

        override fun filter(filter: ListFilter) = Unit

        override fun later(
            session: Session,
            on: Boolean,
        ) = Unit
    }
