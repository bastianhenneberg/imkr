package dev.imkr.app.talk

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performFirstLinkClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.text.TextLayoutResult
import dev.imkr.app.SPLIT
import dev.imkr.app.pane.DIRECT_TAG
import dev.imkr.app.pane.PaneActions
import dev.imkr.app.pane.PaneHeading
import dev.imkr.app.pane.PaneScreen
import dev.imkr.app.pane.PaneUiState
import dev.imkr.app.pane.Typed
import dev.imkr.app.paneActions
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.AskKind
import uniffi.imkr_mobile.TalkAsk
import uniffi.imkr_mobile.TalkWhat
import uniffi.imkr_mobile.TextBlock
import uniffi.imkr_mobile.TextSpan

/** The conversation in its pane's screen: what stays, what is always said, and what may be typed and opened. */
@RunWith(RobolectricTestRunner::class)
class TalkInPaneTest {
    @get:Rule val compose = createComposeRule()

    private var talk by mutableStateOf(TalkUiState())
    private var pane by mutableStateOf(PaneUiState(talk = true, text = "TERMINAL"))
    private val went = mutableListOf<Typed>()

    private val none =
        object : TalkActions {
            override fun older() = Unit

            override fun open(order: ULong) = Unit

            override fun shut() = Unit

            override fun terminal() = Unit
        }

    private val typing =
        object : PaneActions by paneActions {
            override fun direct(typed: List<Typed>) {
                went += typed
            }
        }

    private fun show(
        first: TalkUiState,
        draft: String = "",
    ) {
        talk = first
        compose.setContent {
            PaneScreen(PaneHeading("claude in work", SPLIT, 0u), pane, TextFieldState(draft), typing) { place ->
                TalkPane(talk, none, place)
            }
        }
    }

    private fun words(numbers: IntRange) = numbers.map { said(it, "word $it.") }.toTypedArray()

    private fun upTo(index: Int) = compose.onNode(hasScrollToIndexAction()).performScrollToIndex(index)

    private fun lookAtTheTerminal(meanwhile: () -> Unit = {}) {
        pane = pane.copy(talk = false)
        compose.onNodeWithText("TERMINAL", substring = true).assertExists()
        meanwhile()
        pane = pane.copy(talk = true)
        compose.waitForIdle()
    }

    @Test
    fun `a look at the terminal keeps the place, also when more was said meanwhile`() {
        show(TalkUiState(talk(*words(1..60))))
        upTo(40)
        compose.onNodeWithText("word 18.").assertIsDisplayed()
        lookAtTheTerminal { talk = TalkUiState(talk(*words(1..90), number = 2)) }
        compose.onNodeWithText("word 18.").assertIsDisplayed()
    }

    @Test
    fun `at the end it is at the end again after the terminal`() {
        show(TalkUiState(talk(*words(1..60))))
        lookAtTheTerminal { talk = TalkUiState(talk(*words(1..90), number = 2)) }
        compose.onNodeWithText("word 90.").assertIsDisplayed()
    }

    @Test
    fun `what was unfolded stays so after the terminal`() {
        show(TalkUiState(talk(steps(1, step(1, "Build"), step(2, "Run the tests")))))
        compose.onNodeWithText("2 steps").performClick()
        compose.onNodeWithText("Run the tests", substring = true).assertIsDisplayed()
        lookAtTheTerminal()
        compose.onNodeWithText("Run the tests", substring = true).assertIsDisplayed()
    }

    @Test
    fun `scrolled up it says that the agent waits, and leads there`() {
        show(TalkUiState(talk(*words(1..60), asks = permission("rm -r build"))))
        compose.onNodeWithText("Show").assertDoesNotExist()
        upTo(40)
        compose.onNodeWithText("rm -r build").assertIsNotDisplayed()
        compose.onNodeWithText("May it use Bash?", substring = true).assertIsDisplayed()
        compose.onNodeWithText("Show", substring = true).performClick()
        compose.onNodeWithText("rm -r build").assertIsDisplayed()
        compose.onNodeWithText("Show").assertDoesNotExist()
    }

    @Test
    fun `scrolled up it says so too when only the terminal knows for what`() {
        show(TalkUiState(talk(*words(1..60), state = AgentState.BLOCKED)))
        upTo(40)
        compose.onNodeWithText("It waits for you", substring = true).assertIsDisplayed()
        talk = TalkUiState(talk(*words(1..60), number = 2))
        compose.onNodeWithText("It waits for you", substring = true).assertDoesNotExist()
    }

    @Test
    fun `nothing is typed where the dialog is not seen`() {
        pane = pane.copy(typing = false)
        show(TalkUiState(talk(asks = permission("rm -r build"))), draft = "a draft")
        compose.onNodeWithContentDescription("Enter").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Send").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Type straight into the pane").performClick()
        compose.onNodeWithTag(DIRECT_TAG).performTextInput("1")
        assertEquals(emptyList<Typed>(), went)
        compose.onNodeWithText("Keys do not go to the pane now").assertExists()

        pane = pane.copy(typing = true)
        compose.onNodeWithContentDescription("Enter").assertIsEnabled()
        compose.onNodeWithTag(DIRECT_TAG).performTextInput("1")
        assertEquals(1, went.size)
    }

    private fun link(words: String): TextBlock =
        TextBlock.Paragraph(
            0u,
            listOf(TextSpan(words, bold = false, italic = false, strike = false, code = false, link = ADDRESS)),
        )

    private fun opened() = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity

    @Test
    fun `a link shows its address before it opens`() {
        val row = said(1, "").copy(what = TalkWhat.Said(listOf(link("Answer here")), last = true))
        show(TalkUiState(talk(row)))
        compose.onNodeWithText("Answer here").performFirstLinkClick()
        assertNull(opened())
        compose.onNodeWithText(ADDRESS).assertIsDisplayed()
        compose.onNodeWithText("Open").performClick()
        assertEquals(ADDRESS, opened().dataString)
        compose.onNodeWithText(ADDRESS).assertDoesNotExist()
    }

    /** With real letters: without, each is a pixel wide, and lines break nowhere. */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test
    fun `no command in a plan runs out of sight`() {
        val plan = listOf(TextBlock.Code("make" + " ".repeat(200) + "&& rm -r build"))
        show(TalkUiState(talk(asks = TalkAsk("p", AskKind.PLAN, "", "", "", plan, emptyList(), 0uL))))
        val sideways = SemanticsMatcher.keyIsDefined(SemanticsProperties.HorizontalScrollAxisRange)
        compose.onNode(hasText("rm -r build", substring = true) and sideways).assertDoesNotExist()
        val command = compose.onNodeWithText("rm -r build", substring = true).assertIsDisplayed()
        val drawn = mutableListOf<TextLayoutResult>()
        command.performSemanticsAction(SemanticsActions.GetTextLayoutResult) { layout -> assertTrue(layout(drawn)) }
        val text = drawn.single()
        val last = text.getBoundingBox(text.layoutInput.text.lastIndex)
        assertTrue("in sight to its last letter", last.right <= text.size.width && last.bottom <= text.size.height)
    }

    private companion object {
        const val ADDRESS = "https://phish.example/answer"
    }
}
