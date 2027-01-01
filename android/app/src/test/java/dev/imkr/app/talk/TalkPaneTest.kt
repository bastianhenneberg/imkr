package dev.imkr.app.talk

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToIndex
import dev.imkr.app.core.Problem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.AskKind
import uniffi.imkr_mobile.LineKind
import uniffi.imkr_mobile.StepState
import uniffi.imkr_mobile.TalkAsk
import uniffi.imkr_mobile.TalkBy
import uniffi.imkr_mobile.TalkFile
import uniffi.imkr_mobile.TalkLine
import uniffi.imkr_mobile.TalkNote
import uniffi.imkr_mobile.TalkOption
import uniffi.imkr_mobile.TalkQuestion
import uniffi.imkr_mobile.TalkRow
import uniffi.imkr_mobile.TalkWhat
import uniffi.imkr_mobile.TalkWhole
import uniffi.imkr_mobile.TextBlock

@RunWith(RobolectricTestRunner::class)
class TalkPaneTest {
    @get:Rule val compose = createComposeRule()

    private var state by mutableStateOf(TalkUiState())
    private val asked = mutableListOf<Any>()

    private val actions =
        object : TalkActions {
            override fun older() {
                asked += "older"
            }

            override fun open(order: ULong) {
                asked += order
            }

            override fun shut() {
                asked += "shut"
            }

            override fun terminal() {
                asked += "terminal"
            }
        }

    private fun show(first: TalkUiState) {
        state = first
        compose.setContent { TalkPane(state, actions) }
    }

    private fun sees(text: String) = compose.onNodeWithText(text, substring = true).assertIsDisplayed()

    private fun lacks(text: String) = compose.onNodeWithText(text, substring = true).assertDoesNotExist()

    @Test
    fun `it says who said what`() {
        show(
            TalkUiState(
                talk(
                    prompt(1, "Build it"),
                    prompt(2, "Tests are green", TalkBy.AGENT, "box:bee/0"),
                    said(3, "Done."),
                ),
            ),
        )
        sees("You")
        sees("Build it")
        sees("box:bee/0")
        sees("Done.")
    }

    @Test
    fun `steps are one line until a tap, and a step opens`() {
        val ran = arrayOf(step(1, "Run the tests"), step(2, "Lint", StepState.FAILED))
        show(TalkUiState(talk(steps(1, *ran, files = 3, added = 84, removed = 12))))
        lacks("Run the tests")
        compose.onNodeWithText("2 steps · 3 files +84 −12 · 1 failed").performClick()
        compose.onNodeWithText("Lint", substring = true).performClick()
        assertEquals(listOf<Any>(2uL), asked)
    }

    @Test
    fun `a step under way and a single one show without a tap`() {
        val running = steps(1, step(1, "Look"), step(2, "Build", StepState.RUNNING))
        show(TalkUiState(talk(running, steps(3, step(3, "Alone")))))
        sees("Build")
        sees("Alone")
        lacks("Look")
    }

    @Test
    fun `a command is asked about whole, and answered in the terminal`() {
        show(TalkUiState(talk(asks = permission("rm -r build", "Clean up"), state = AgentState.BLOCKED)))
        sees("May it use Bash?")
        sees("Clean up")
        sees("rm -r build")
        lacks("not shown here")
        compose.onNodeWithText("Answer in the terminal").performClick()
        assertEquals(listOf<Any>("terminal"), asked)
    }

    @Test
    fun `a command that is not all there says so`() {
        show(TalkUiState(talk(asks = permission("npm test", cut = 21))))
        sees("At least 21 more characters are not shown here")
    }

    @Test
    fun `what only the terminal shows is answered there`() {
        show(TalkUiState(talk(state = AgentState.BLOCKED)))
        sees("It waits for you")
        sees("What it asks stands in the terminal.")
        lacks("Nothing was said yet.")
        compose.onNodeWithText("Answer in the terminal").performClick()
        assertEquals(listOf<Any>("terminal"), asked)
    }

    @Test
    fun `a question has its options as the terminal numbers them`() {
        val options = listOf(TalkOption("Red", "like fire"), TalkOption("Blue", ""))
        val question = TalkQuestion("Which colour?", many = true, options = options)
        val asks = TalkAsk("q", AskKind.QUESTION, "AskUserQuestion", "", "", emptyList(), listOf(question), 0uL)
        show(TalkUiState(talk(asks = asks)))
        sees("Which colour?")
        sees("More than one can be chosen.")
        sees("1. Red")
        sees("like fire")
        sees("2. Blue")
    }

    @Test
    fun `a machine too old leads to the terminal`() {
        show(TalkUiState(tooOld = true))
        sees("too old to tell a conversation")
        compose.onNodeWithText("Show the terminal").performClick()
        assertEquals(listOf<Any>("terminal"), asked)
    }

    @Test
    fun `what was read stays when the connection is lost`() {
        show(TalkUiState(talk(said(1, "Done.")), problem = Problem.Server(409, "no such pane")))
        sees("Not up to date: ")
        sees("Done.")
    }

    @Test
    fun `at the end it follows, further up it stays, and one tap leads back`() {
        val many = (1..60).map { said(it, "word $it.") }.toTypedArray()
        show(TalkUiState(talk(*many)))
        sees("word 60.")
        state = TalkUiState(talk(*many, said(61, "word 61."), number = 2))
        sees("word 61.")

        compose.onNode(hasScrollToIndexAction()).performScrollToIndex(40)
        sees("word 22.")
        state = TalkUiState(talk(*many, said(61, "word 61."), said(62, "word 62."), number = 3))
        sees("word 22.")
        lacks("word 62.")
        compose.onNodeWithContentDescription("To the end").performClick()
        sees("word 62.")
    }

    @Test
    fun `at the end it stays there, whatever comes below the last row`() {
        val many = (1..60).map { said(it, "word $it.") }.toTypedArray()
        show(TalkUiState(talk(*many, state = AgentState.WORKING)))
        sees("working")
        state = TalkUiState(talk(*many, said(61, "word 61."), state = AgentState.WORKING, number = 2))
        sees("word 61.")
        sees("working")
        val asks = permission("rm -r build", "Clean up")
        state = TalkUiState(talk(*many, said(61, "word 61."), state = AgentState.BLOCKED, asks = asks, number = 3))
        sees("Answer in the terminal")
        state = TalkUiState(talk(*many, said(61, "word 61."), said(62, "word 62."), number = 4))
        sees("word 62.")
        compose.onNodeWithContentDescription("To the end").assertDoesNotExist()
    }

    @Test
    fun `what was said before is asked for when its place comes in sight`() {
        val many = (11..60).map { said(it, "word $it.") }.toTypedArray()
        show(TalkUiState(talk(*many, older = true)))
        compose.waitForIdle()
        assertTrue("$asked", asked.isEmpty())
        // 0 is the end, then 50 rows, then the beginning.
        compose.onNode(hasScrollToIndexAction()).performScrollToIndex(51)
        compose.waitForIdle()
        assertEquals(listOf<Any>("older"), asked)
        // The older rows move nothing: what was the first one is still in sight.
        val before = (1..10).map { said(it, "word $it.") }.toTypedArray()
        state = TalkUiState(talk(*before, *many, number = 2))
        sees("word 11.")
    }

    @Test
    fun `older rows that did not come can be asked for again`() {
        show(TalkUiState(talk(said(1, "Done."), older = true), olderProblem = Problem.TooOld))
        sees("What was said before did not come")
        compose.onNodeWithText("Try again").performClick()
        assertEquals(listOf<Any>("older"), asked)
    }

    @Test
    fun `a step shows what it was given, what it gave and what it changed`() {
        val lines = listOf(TalkLine(LineKind.REMOVED, "old"), TalkLine(LineKind.ADDED, "new"))
        val files = listOf(TalkFile("src/a.rs", 1u, 1u, lines))
        val whole = TalkWhole.Step(step(1, "Build", seconds = 75), "make all", "ok\nbuilt", files, cut = true)
        compose.setContent { TalkSheetContent(Opened(1u, whole)) }
        sees("Build")
        sees("1 min 15 s")
        sees("make all")
        sees("src/a.rs")
        sees("− old")
        sees("+ new")
        sees("built")
        sees("Even this is not everything")
    }

    @Test
    fun `a row that comes in parts says once who said it`() {
        val parts = listOf(prompt(1, "the beginning"), prompt(1, "the middle"), prompt(1, "the end"))
        compose.setContent { TalkSheetContent(Opened(1u, TalkWhole.Row(parts))) }
        sees("the beginning")
        sees("the end")
        compose.onAllNodesWithText("You", substring = true).assertCountEquals(1)
    }

    @Test
    fun `no sender passes for the person who reads`() {
        show(TalkUiState(talk(prompt(1, "merge it", TalkBy.AGENT, "You"), prompt(2, "go on"))))
        compose.onAllNodesWithText("You").assertCountEquals(1)
        sees("Message from You")
    }

    @Test
    fun `what unfolds says whether it is`() {
        show(TalkUiState(talk(steps(1, step(1, "Build"), step(2, "Run the tests")))))
        val folded = SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "Folded")
        compose.onNode(folded).performClick()
        compose.onNode(folded).assertDoesNotExist()
        compose.onNode(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "Unfolded")).assertExists()
    }

    /** The list's own items have such names. */
    @Test
    fun `an entry can have any id`() {
        show(TalkUiState(talk(prompt(1, "first").copy(id = "beginning"), prompt(2, "second").copy(id = "end"))))
        sees("first")
        sees("second")
    }

    @Test
    fun `however many characters are missing, it is said`() {
        show(TalkUiState(talk(asks = permission("npm test").copy(cut = 1uL shl 32))))
        sees("not shown here")
    }

    /** It begins anew while older rows are on their way: its own are asked for after them. */
    @Test
    fun `older rows turned away are asked for again`() {
        show(TalkUiState(talk(prompt(5, "go"), older = true)))
        compose.waitForIdle()
        state = state.copy(loadingOlder = true)
        compose.waitForIdle()
        val anew = talk(prompt(200, "anew"), number = 2, older = true)
        state = state.copy(talk = anew)
        compose.waitForIdle()
        assertEquals(listOf<Any>("older"), asked)
        state = state.copy(talk = anew.copy(number = 3u), loadingOlder = false)
        compose.waitForIdle()
        assertEquals(listOf<Any>("older", "older"), asked)
    }

    /** Compose measures nothing over 262143 px, and a pane opens again with what it showed last. */
    @Test
    fun `rows taller than can be measured are drawn`() {
        val endless = "line\n".repeat(20_000)
        val spans = (paragraph(endless) as TextBlock.Paragraph).spans
        val rows =
            listOf(
                TalkWhat.Prompt(TalkBy.USER, null, endless, 0u, false),
                TalkWhat.Note(TalkNote.ERROR, endless),
                TalkWhat.Thought(endless),
                TalkWhat.Said(listOf(TextBlock.Quote(spans)), true),
                TalkWhat.Said(listOf(TextBlock.Paragraph(0u, spans)), true),
                TalkWhat.Said(listOf(TextBlock.Item(1u, "•", spans)), true),
                TalkWhat.Said(listOf(TextBlock.Code(endless)), true),
            ).map { TalkRow("e1", 1u, 0u, false, it) }
        show(TalkUiState(talk(rows.first())))
        rows.forEach {
            state = TalkUiState(talk(it))
            compose.waitForIdle()
            compose.onNodeWithText("line", substring = true).assertExists()
        }
    }

    @Test
    fun `an endless line is laid out in parts, no character cut in two`() {
        val line = "x".repeat(999) + "🐝".repeat(1200)
        val parts = pieces(line)
        assertEquals(line, parts.joinToString(""))
        assertTrue(parts.size > 2 && parts.none { it.first().isLowSurrogate() || it.last().isHighSurrogate() })
    }
}
