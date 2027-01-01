package dev.imkr.app.talk

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performSemanticsAction
import com.github.takahirom.roborazzi.captureRoboImage
import dev.imkr.app.PHONE
import dev.imkr.app.SPLIT
import dev.imkr.app.pane.PaneHeading
import dev.imkr.app.pane.PaneScreen
import dev.imkr.app.pane.PaneUiState
import dev.imkr.app.paneActions
import dev.imkr.app.ui.ImkrTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.LineKind
import uniffi.imkr_mobile.StepState
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkBy
import uniffi.imkr_mobile.TalkFile
import uniffi.imkr_mobile.TalkLine
import uniffi.imkr_mobile.TalkNote
import uniffi.imkr_mobile.TalkRow
import uniffi.imkr_mobile.TalkWhat
import uniffi.imkr_mobile.TalkWhole
import uniffi.imkr_mobile.TextBlock
import uniffi.imkr_mobile.TextSpan

/** The conversation as it looks, compared with the PNGs in src/test/screenshots like ScreenshotTest. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = PHONE)
class TalkScreenshotTest {
    @get:Rule val compose = createComposeRule()

    private val none =
        object : TalkActions {
            override fun older() = Unit

            override fun open(order: ULong) = Unit

            override fun shut() = Unit

            override fun terminal() = Unit
        }

    private fun show(content: @Composable () -> Unit) = compose.setContent { ImkrTheme(content) }

    private fun showTalk(talk: Talk) =
        show {
            val heading = PaneHeading("claude in fenster", SPLIT, 0u)
            val state = TalkUiState(talk, live = true)
            val pane = PaneUiState(talk = true, typing = state.typing)
            PaneScreen(heading, pane, TextFieldState(), paneActions) { place ->
                TalkPane(state, none, place)
            }
        }

    /** The rows once more: two with one id are none the core gives. */
    private fun Array<TalkRow>.again() = map { it.copy(id = "again-${it.id}") }.toTypedArray()

    private fun capture(name: String) = compose.onRoot().captureRoboImage("src/test/screenshots/$name.png")

    private fun span(
        text: String,
        code: Boolean = false,
    ) = TextSpan(text, bold = false, italic = false, code = code, strike = false, link = null)

    private val worked =
        steps(
            4,
            step(4, "Read the parser", tool = "Read"),
            step(5, "Edit src/parser.rs", tool = "Edit"),
            step(6, "Run the tests", StepState.FAILED, seconds = 48),
            step(7, "Run the tests again", seconds = 51),
            files = 3,
            added = 84,
            removed = 12,
        )

    private val answer =
        TalkRow(
            "e8",
            8uL,
            0uL,
            false,
            TalkWhat.Said(
                listOf(
                    paragraph("The parser reads both forms now. Two things you should know:"),
                    TextBlock.Item(1u, "•", listOf(span("Old files stay readable."))),
                    TextBlock.Item(1u, "•", listOf(span("The new form is "), span("v2", code = true), span("."))),
                    TextBlock.Code("cargo test parser\n42 passed"),
                ),
                last = true,
            ),
        )

    private val rows =
        arrayOf(
            prompt(1, "Can the parser read the new form without breaking old files?"),
            TalkRow(
                "e2",
                2uL,
                0uL,
                false,
                TalkWhat.Thought(
                    "The version is in the first line, so the old reader can stay as it is " +
                        "and the new one goes beside it.",
                ),
            ),
            said(3, "I will look at how it tells the forms apart first."),
            worked,
            answer,
            prompt(9, "Tests on the Mac are green.", TalkBy.AGENT, "macmachine:bee-mac/0"),
        )

    @Test
    fun `a conversation`() {
        showTalk(talk(*rows, state = AgentState.WORKING))
        capture("talk")
    }

    @Test
    fun `its steps one by one`() {
        val compacted = TalkRow("e0", 0uL, 0uL, false, TalkWhat.Note(TalkNote.INTERRUPTED, ""))
        showTalk(talk(compacted, worked, steps(9, step(9, "git push", StepState.REFUSED)), state = AgentState.IDLE))
        // Not a touch: its ripple would be in the picture, as far as it got.
        compose.onNodeWithText("4 steps", substring = true).performSemanticsAction(SemanticsActions.OnClick)
        capture("talk_steps")
    }

    @Test
    fun `a command that waits for a yes`() {
        val command = "rm -r target\ncargo build --release"
        val asks = permission(command, "Build the release from scratch", cut = 21)
        showTalk(talk(*rows, state = AgentState.BLOCKED, asks = asks))
        capture("talk_asks")
    }

    @Test
    fun `scrolled up while a command waits for a yes`() {
        showTalk(talk(*rows, *rows.again(), state = AgentState.BLOCKED, asks = permission("rm -r target")))
        compose.onNode(hasScrollToIndexAction()).performScrollToIndex(3)
        capture("talk_waits_below")
    }

    @Test
    fun `an agent that waits for what only its terminal shows`() {
        showTalk(talk(*rows, state = AgentState.BLOCKED))
        capture("talk_waits")
    }

    @Test
    fun `all of a step`() {
        val lines =
            listOf(
                TalkLine(LineKind.PLACE, "@@ -3,3 +3,3 @@"),
                TalkLine(LineKind.SAME, "fn read(text: &str) {"),
                TalkLine(LineKind.REMOVED, "    old(text)"),
                TalkLine(LineKind.ADDED, "    if v2(text) { new(text) } else { old(text) }"),
            )
        val files = listOf(TalkFile("src/parser.rs", 1u, 1u, lines))
        val edit = step(5, "Edit src/parser.rs", tool = "Edit", seconds = 2)
        val whole = TalkWhole.Step(edit, "", "The file was changed.", files, false)
        show { Surface(Modifier.fillMaxSize()) { TalkSheetContent(Opened(5u, whole)) } }
        capture("talk_step")
    }
}
