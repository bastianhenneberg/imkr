package dev.imkr.app.pane

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertHeightIsEqualTo
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertTouchHeightIsEqualTo
import androidx.compose.ui.test.assertTouchWidthIsEqualTo
import androidx.compose.ui.test.click
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.test.swipeDown
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.test.swipeRight
import androidx.compose.ui.test.swipeUp
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.compose.ui.unit.width
import dev.imkr.app.Recompositions
import dev.imkr.app.SPLIT
import dev.imkr.app.WAITING_STATE
import dev.imkr.app.core.Problem
import dev.imkr.app.sessions.waitingAfter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneSplit
import uniffi.imkr_mobile.Session

@RunWith(RobolectricTestRunner::class)
class PaneScreenTest {
    @get:Rule val compose = createComposeRule()

    private val draft = TextFieldState()
    private val asked = mutableListOf<Any>()
    private var backs = 0

    private val actions =
        object : PaneActions {
            override fun answers() {
                asked += "answers"
            }

            override fun change(change: PaneChange) {
                asked += change
            }

            override fun send(enter: Boolean) {
                asked += if (enter) "send" else "type"
            }

            override fun key(key: PaneKey) {
                asked += key
            }

            override fun direct(typed: List<Typed>) {
                asked.add(typed)
            }

            override fun back() {
                backs++
            }

            override fun fit(fit: PaneFit) = Unit

            override fun wheel(lines: Int) {
                asked += "wheel $lines"
            }

            override fun toEnd() {
                asked += "to the end"
            }

            override fun phoneSize(on: Boolean) {
                asked += if (on) "phone size on" else "phone size off"
            }

            override fun talk(on: Boolean) {
                asked += if (on) "talk on" else "talk off"
            }

            override fun showLayout(on: Boolean) {
                asked += if (on) "layout on" else "layout off"
            }

            override fun switchTo(pane: Pane) {
                asked += "to ${pane.id}"
            }

            override fun dictate(step: DictateStep) {
                asked += "dictate $step"
            }

            override fun notes() {
                asked += "notes"
            }

            override fun nextWaiting() {
                asked += "next waiting"
            }
        }

    private fun show(state: PaneUiState) {
        compose.setContent { PaneScreen(PaneHeading("claude in work"), state, draft, actions) }
    }

    /**
     * Pane [pane] of [SPLIT] on screen, with its windows over it; its window's
     * layout too while shown, from [layout] on, as its switch leaves it.
     */
    private fun showIn(
        pane: Int,
        session: Session = SPLIT,
        layout: Boolean = true,
    ) {
        compose.setContent {
            var shown by remember { mutableStateOf(layout) }
            val switching =
                object : PaneActions by actions {
                    override fun showLayout(on: Boolean) {
                        actions.showLayout(on)
                        shown = on
                    }
                }
            val heading = PaneHeading("claude in android-fenster", session, pane.toULong(), shown)
            PaneScreen(heading, PaneUiState(text = "$ "), draft, switching)
        }
    }

    @Test
    fun `where an agent runs the conversation is one tap away, elsewhere not`() {
        var pane by mutableStateOf(0)
        compose.setContent {
            PaneScreen(PaneHeading("work", SPLIT, pane.toULong()), PaneUiState(text = "$ "), draft, actions)
        }
        compose.onNodeWithContentDescription("Conversation").assertIsOff().performClick()
        assertEquals(listOf<Any>("talk on"), asked)
        pane = 1
        compose.onNodeWithContentDescription("Conversation").assertDoesNotExist()
    }

    @Test
    fun `the conversation is in the terminal's place, typing stays`() {
        val state = PaneUiState(text = "the terminal", talk = true, readProblem = Problem.TooOld)
        compose.setContent {
            // The agent ended meanwhile: the way back stays.
            PaneScreen(PaneHeading("work", SPLIT, 1u), state, draft, actions) { Text("the conversation", it) }
        }
        compose.onNodeWithText("the conversation").assertExists()
        compose.onNodeWithContentDescription("Phone size").assertDoesNotExist()
        compose.onNodeWithText("Not up to date", substring = true).assertDoesNotExist()
        compose.onNodeWithText("Text for the pane").performTextInput("go on")
        compose.onNodeWithContentDescription("Send").performClick()
        compose.onNodeWithContentDescription("Conversation").assertIsOn().performClick()
        assertEquals(listOf<Any>("send", "talk off"), asked)
    }

    @Test
    fun `the session's windows are tabs, the one on screen selected`() {
        showIn(pane = 1)
        compose.onNodeWithContentDescription("Window 1 fenster").assertIsSelected()
        compose.onNodeWithContentDescription("Window 2 docs").assertIsNotSelected().performClick()
        // The window's agent, as on the session list.
        assertEquals(listOf<Any>("to 3"), asked)
        // The window on screen is not opened again.
        compose.onNodeWithContentDescription("Window 1 fenster").performClick()
        assertEquals(listOf<Any>("to 3"), asked)
    }

    @Test
    fun `the window's layout shows its panes, the one on screen selected, a tap opens another`() {
        showIn(pane = 1)
        compose.onNodeWithContentDescription("Pane 2, zsh, no agent").assertIsSelected()
        compose.onNodeWithContentDescription("Pane 1, claude, working").assertIsNotSelected().performClick()
        compose.onNodeWithContentDescription("Pane 3, cargo, no agent").performClick()
        compose.onNodeWithText("2 of 3").assertExists()
        assertEquals(listOf<Any>("to 0", "to 2"), asked)
    }

    @Test
    fun `the layout draws the panes where the machine lays them out`() {
        showIn(pane = 0)

        fun box(said: String) = compose.onNodeWithContentDescription(said).getUnclippedBoundsInRoot()
        val claude = box("Pane 1, claude, working")
        val zsh = box("Pane 2, zsh, no agent")
        val cargo = box("Pane 3, cargo, no agent")
        // The agent on the left, all the way down; the two others on its right, one above the other.
        assertTrue("$claude $zsh", claude.right <= zsh.left)
        assertEquals(zsh.left, cargo.left)
        assertTrue("$zsh $cargo", zsh.bottom <= cargo.top)
        assertTrue("$claude $cargo", claude.bottom >= cargo.bottom - 1.dp)
    }

    @Test
    fun `title, tabs and layout take 128 dp over the pane, each 48 or 40 high`() {
        showIn(pane = 1)
        val tabs = compose.onNodeWithTag(TABS_TAG).getUnclippedBoundsInRoot()
        val map = compose.onNodeWithTag(MAP_TAG).getUnclippedBoundsInRoot()
        // Title bar 48, tabs 40 (with their divider), the layout's row 40: the pane starts at 128 dp.
        assertEquals(48.dp, tabs.top)
        assertEquals(88.dp, tabs.bottom)
        assertEquals(128.dp, map.bottom)
        compose.onNodeWithContentDescription("Window 1 fenster").assertHeightIsEqualTo(40.dp)
        // The arrows are 40 dp high and still 48 dp targets.
        compose
            .onNodeWithContentDescription("Next pane")
            .assertHeightIsEqualTo(40.dp)
            .assertTouchHeightIsEqualTo(48.dp)
    }

    @Test
    fun `the layout starts folded away, its switch in the bar shows and hides it`() {
        showIn(pane = 1, layout = false)
        compose.onNodeWithTag(MAP_TAG).assertDoesNotExist()
        // Folded, the pane starts under the tabs, at 88 dp.
        assertEquals(88.dp, compose.onNodeWithTag(TABS_TAG).getUnclippedBoundsInRoot().bottom)
        val switch = compose.onNodeWithContentDescription("Panes of the window")
        switch.assertIsOff().assertTouchWidthIsEqualTo(48.dp).performClick()
        compose.onNodeWithTag(MAP_TAG).assertExists()
        switch.assertIsOn()
        // A pane picked from it: the layout stays until the switch folds it away.
        compose.onNodeWithContentDescription("Pane 3, cargo, no agent").performClick()
        compose.onNodeWithTag(MAP_TAG).assertExists()
        switch.performClick()
        compose.onNodeWithTag(MAP_TAG).assertDoesNotExist()
        assertEquals(listOf<Any>("layout on", "to 2", "layout off"), asked)
    }

    @Test
    fun `a window of one pane has no layout switch`() {
        showIn(pane = 3, layout = false)
        compose.onNodeWithTag(TABS_TAG).assertExists()
        compose.onNodeWithContentDescription("Panes of the window").assertDoesNotExist()
    }

    @Test
    fun `the arrows and a swipe go to the window's next and previous pane`() {
        showIn(pane = 1)
        compose.onNodeWithContentDescription("Next pane").assertTouchWidthIsEqualTo(48.dp).performClick()
        compose.onNodeWithContentDescription("Previous pane").performClick()
        compose.onNodeWithTag(MAP_TAG).performTouchInput { swipeLeft() }
        compose.onNodeWithTag(MAP_TAG).performTouchInput { swipeRight() }
        assertEquals(listOf<Any>("to 2", "to 0", "to 2", "to 0"), asked)
    }

    @Test
    fun `the first pane has no previous`() {
        showIn(pane = 0)
        compose.onNodeWithContentDescription("Previous pane").assertIsNotEnabled()
        compose.onNodeWithTag(MAP_TAG).performTouchInput { swipeRight() }
        assertEquals(emptyList<Any>(), asked)
    }

    @Test
    fun `the last pane has no next`() {
        showIn(pane = 2)
        compose.onNodeWithContentDescription("Next pane").assertIsNotEnabled()
        compose.onNodeWithTag(MAP_TAG).performTouchInput { swipeLeft() }
        assertEquals(emptyList<Any>(), asked)
    }

    @Test
    fun `a window of one pane has tabs but no layout`() {
        showIn(pane = 3)
        compose.onNodeWithTag(TABS_TAG).assertExists()
        compose.onNodeWithContentDescription("Window 2 docs").assertIsSelected()
        compose.onNodeWithTag(MAP_TAG).assertDoesNotExist()
    }

    @Test
    fun `a machine that does not say where panes sit gets them side by side`() {
        val older = SPLIT.copy(panes = SPLIT.panes.map { it.copy(rect = null) })
        showIn(pane = 0, session = older)
        val boxes =
            listOf("Pane 1, claude, working", "Pane 2, zsh, no agent", "Pane 3, cargo, no agent")
                .map { compose.onNodeWithContentDescription(it).getUnclippedBoundsInRoot() }
        assertTrue("$boxes", boxes.zipWithNext().all { (a, b) -> a.right <= b.left && a.top == b.top })
    }

    @Test
    fun `without its session known yet, the pane shows no tabs`() {
        show(PaneUiState(text = "$ "))
        compose.onNodeWithTag(TABS_TAG).assertDoesNotExist()
        compose.onNodeWithTag(MAP_TAG).assertDoesNotExist()
        compose.onNodeWithContentDescription("Panes of the window").assertDoesNotExist()
    }

    @Test
    fun `shows the pane's text under its title`() {
        show(PaneUiState(text = "$ make test\nok: 42 passed"))
        compose.onNodeWithText("claude in work").assertExists()
        compose.onNodeWithText("$ make test\nok: 42 passed").assertExists()
    }

    /** How far the wheel was turned in all, positive up. */
    private fun turned() =
        asked
            .filterIsInstance<String>()
            .filter { it.startsWith("wheel ") }
            .sumOf { it.removePrefix("wheel ").toInt() }

    @Test
    fun `a swipe down over a screen that holds all of the text turns the program's wheel up, a swipe up down`() {
        // A full screen agent: its text is one screen, its transcript is its own.
        show(PaneUiState(text = "> scrolled by its program"))
        compose.onNodeWithText("> scrolled by its program").performTouchInput { swipeDown() }
        assertTrue("$asked", turned() > 0)
        asked.clear()
        compose.onNodeWithText("> scrolled by its program").performTouchInput { swipeUp() }
        assertTrue("$asked", turned() < 0)
    }

    @Test
    fun `history the phone holds scrolls on the phone, the program's wheel stays still`() {
        val text = (1..300).joinToString("\n") { "line $it" }
        show(PaneUiState(text = text))
        compose.onNodeWithContentDescription("To the end").assertDoesNotExist()
        compose.onNodeWithText(text).performTouchInput { swipeDown() }
        assertEquals(0, turned())
        // Above the end now: one tap back.
        compose.onNodeWithContentDescription("To the end").performClick()
        compose.onNodeWithContentDescription("To the end").assertDoesNotExist()
        assertEquals(listOf<Any>("to the end"), asked)
    }

    @Test
    fun `dragging through the text recomposes the screen only when the button to the end comes`() {
        val text = (1..300).joinToString("\n") { "line $it" }
        val counted = Recompositions()
        compose.setContent {
            counted.Counted { PaneScreen(PaneHeading("claude in work"), PaneUiState(text = text), draft, actions) }
        }
        val pane = compose.onNodeWithText(text)
        pane.performTouchInput { down(center) }
        // The first steps bring the button to the end; what it takes is not counted.
        repeat(3) { pane.performTouchInput { moveBy(Offset(0f, 30f)) } }
        compose.onNodeWithContentDescription("To the end").assertExists()
        counted.forced = 0
        repeat(DRAG_STEPS) { pane.performTouchInput { moveBy(Offset(0f, 30f)) } }
        pane.performTouchInput { up() }
        // The text moves in the draw phase: no step recomposes the screen around it.
        assertEquals(0, counted.forced)
    }

    @Test
    fun `read back in the program, a button goes to the end`() {
        show(PaneUiState(text = "> older answers", scrolledBack = 6))
        compose.onNodeWithContentDescription("To the end").performClick()
        assertEquals(listOf<Any>("to the end"), asked)
    }

    @Test
    fun `a wheel the machine is too old for is said, the text stays`() {
        show(PaneUiState(text = "$ ", scrollProblem = Problem.TooOld))
        compose.onNodeWithText("Not scrolled", substring = true).assertExists()
        compose.onNodeWithText("$ ").assertExists()
    }

    @Test
    fun `send needs a draft, and types it with Enter`() {
        show(PaneUiState(text = ""))
        compose.onNodeWithContentDescription("Send").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Send").performTouchInput { longClick() }
        compose.onNodeWithText("Type only, without Enter").assertDoesNotExist()
        draft.edit { append("yes") }
        compose.onNodeWithContentDescription("Send").assertIsEnabled().performClick()
        assertEquals(listOf<Any>("send"), asked)
        compose.onNodeWithText("Type only, without Enter").assertDoesNotExist()
    }

    @Test
    fun `a long press on send types without Enter, and says so to a screen reader`() {
        draft.edit { append("yes") }
        show(PaneUiState(text = ""))
        compose
            .onNodeWithContentDescription("Send")
            .assert(
                SemanticsMatcher("its long press named") {
                    it.config.getOrNull(SemanticsActions.OnLongClick)?.label == "Type without Enter"
                },
            )
        compose.onNodeWithContentDescription("Send").performTouchInput { longClick() }
        compose.onNodeWithText("Type only, without Enter").performClick()
        assertEquals(listOf<Any>("type"), asked)
        compose.onNodeWithText("Type only, without Enter").assertDoesNotExist()
    }

    @Test
    fun `the keyboard symbol types straight into the pane, and back`() {
        show(PaneUiState(text = "$ "))
        compose.onNodeWithTag(DIRECT_TAG).assertDoesNotExist()
        compose
            .onNodeWithContentDescription("Type straight into the pane")
            .assertTouchHeightIsEqualTo(48.dp)
            .performClick()
        compose.onNodeWithTag(DIRECT_TAG).assertIsFocused()
        // Nothing to send: each key went already.
        compose.onNodeWithContentDescription("Send").assertDoesNotExist()
        compose.onNodeWithTag(DIRECT_TAG).performTextInput("ls")
        compose.onNodeWithTag(DIRECT_TAG).performTextInput("\n")
        assertEquals(
            listOf<Any>(listOf(Typed.Text("ls")), listOf(Typed.Keys(listOf(PaneKey.ENTER)))),
            asked,
        )
        // The key bar stays.
        compose.onNodeWithContentDescription("Esc").assertExists()
        compose.onNodeWithContentDescription("Back to the text field").performClick()
        compose.onNodeWithTag(DIRECT_TAG).assertDoesNotExist()
        compose.onNodeWithContentDescription("Send").assertExists()
    }

    @Test
    fun `typing straight in, Backspace deletes in the pane, also with nothing typed`() {
        show(PaneUiState(text = "$ "))
        compose.onNodeWithContentDescription("Type straight into the pane").performClick()
        compose.onNodeWithTag(DIRECT_TAG).performKeyInput { pressKey(Key.Backspace) }
        compose.onNodeWithTag(DIRECT_TAG).performKeyInput { pressKey(Key.Backspace) }
        assertEquals(
            listOf<Any>(listOf(Typed.Keys(listOf(PaneKey.BACKSPACE))), listOf(Typed.Keys(listOf(PaneKey.BACKSPACE)))),
            asked,
        )
        // Nothing of it stays in the field.
        compose.onNodeWithTag(DIRECT_TAG).performTextInput("a")
        compose
            .onNodeWithTag(DIRECT_TAG)
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.EditableText, AnnotatedString(" ")))
    }

    @Test
    fun `the field takes the whole width, the send arrow inside it`() {
        show(PaneUiState(text = "$ "))
        val root = compose.onRoot().getUnclippedBoundsInRoot()
        val field = compose.onNodeWithTag(INPUT_TAG).getUnclippedBoundsInRoot()
        val send = compose.onNodeWithContentDescription("Send").getUnclippedBoundsInRoot()
        // 12 dp from each edge, as the key bar above.
        assertEquals(root.width - 24.dp, field.width)
        assertTrue("$send in $field", send.left >= field.left && send.right <= field.right)
        assertTrue("$send in $field", send.bottom <= field.bottom && send.top >= field.top)
    }

    @Test
    fun `every key of the bar types its key`() {
        show(PaneUiState(text = ""))
        for (said in listOf("Esc", "Tab", "Enter", "Ctrl-C", "Clear", "Up", "Down", "Left", "Right")) {
            compose.onNodeWithContentDescription(said).performScrollTo().performClick()
        }
        assertEquals(
            listOf(
                PaneKey.ESC,
                PaneKey.TAB,
                PaneKey.ENTER,
                PaneKey.CTRL_C,
                PaneKey.CTRL_L,
                PaneKey.UP,
                PaneKey.DOWN,
                PaneKey.LEFT,
                PaneKey.RIGHT,
            ),
            asked,
        )
    }

    @Test
    fun `keys, send and the keyboard symbol are drawn small and still 48 dp targets`() {
        show(PaneUiState(text = ""))
        draft.setTextAndPlaceCursorAtEnd("ls")
        for (said in listOf("Send", "Type straight into the pane")) {
            compose
                .onNodeWithContentDescription(said)
                .assertHeightIsEqualTo(36.dp)
                .assertTouchWidthIsEqualTo(48.dp)
                .assertTouchHeightIsEqualTo(48.dp)
        }
        for (said in listOf("Esc", "Tab", "Up", "Down", "Left", "Right", "Enter", "Ctrl-C", "Clear")) {
            compose
                .onNodeWithContentDescription(said)
                .performScrollTo()
                .assertHeightIsEqualTo(34.dp)
                .assertTouchHeightIsEqualTo(48.dp)
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE) // real font metrics: the default mode's make one line 36 dp
    fun `one line high, the field is 44 dp, the controls' 36 and 4 around them`() {
        show(PaneUiState(text = ""))
        for (typed in listOf("", "ls")) {
            draft.setTextAndPlaceCursorAtEnd(typed)
            compose.waitForIdle()
            assertEquals(44.dp, compose.onNodeWithTag(INPUT_TAG).getUnclippedBoundsInRoot().height)
        }
    }

    @Test
    fun `a tap just beside a small key or send still hits it`() {
        show(PaneUiState(text = ""))
        draft.setTextAndPlaceCursorAtEnd("ls")
        // 6 dp above the drawn key, 3 dp below the drawn circle: outside each, inside its 48 dp.
        compose.onNodeWithContentDescription("Tab").performTouchInput { click(Offset(centerX, -6.dp.toPx())) }
        compose.onNodeWithContentDescription("Send").performTouchInput {
            click(Offset(centerX, height + 3.dp.toPx()))
        }
        assertEquals(listOf<Any>(PaneKey.TAB, "send"), asked)
    }

    @Test
    fun `keys with an unmistakable symbol show it, the others their name`() {
        show(PaneUiState(text = ""))
        for (symbol in listOf("Tab", "Up", "Down", "Left", "Right", "Enter")) {
            compose.onNodeWithText(symbol).assertDoesNotExist()
        }
        compose.onNodeWithText("Esc").assertExists()
        compose.onNodeWithText("Ctrl-C").performScrollTo().assertExists()
    }

    @Test
    fun `the field grows to four lines, then scrolls inside`() {
        show(PaneUiState(text = "$ "))
        val field = compose.onNodeWithTag(INPUT_TAG)
        val pane = compose.onNodeWithText("$ ")

        fun lines(count: Int): Pair<Dp, Dp> {
            draft.setTextAndPlaceCursorAtEnd(List(count) { "line $it" }.joinToString("\n"))
            compose.waitForIdle()
            return field.getUnclippedBoundsInRoot().height to pane.getUnclippedBoundsInRoot().height
        }
        val one = lines(1)
        val four = lines(INPUT_LINES)
        assertTrue("$one, $four", four.first > one.first)
        // Neither the field nor the pane above changes any more.
        assertEquals(four, lines(40))
    }

    @Test
    fun `nothing more is typed while typing`() {
        draft.edit { append("ls") }
        show(PaneUiState(text = "", sending = true))
        compose.onNodeWithContentDescription("Send").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Esc").assertIsNotEnabled()
    }

    @Test
    fun `problems are said, the text stays`() {
        show(
            PaneUiState(
                text = "$ ",
                readProblem = Problem.Server(500, "broken"),
                sendProblem = Problem.Unreachable("100.64.1.2", 7681, "no answer in time"),
            ),
        )
        compose.onNodeWithText("Not up to date: The machine said: broken (HTTP 500).").assertExists()
        compose.onNodeWithText("Cannot reach 100.64.1.2, port 7681: no answer in time.").assertExists()
        compose.onNodeWithText("$ ").assertExists()
    }

    @Test
    fun `the phone size switch shows the setting and switches it`() {
        show(PaneUiState(text = "$ ", phoneSize = true))
        compose.onNodeWithText("Phone size").assertDoesNotExist()
        compose
            .onNodeWithContentDescription("Phone size")
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
            .assertIsOn()
            .performClick()
        assertEquals(listOf<Any>("phone size off"), asked)
    }

    @Test
    fun `the notepad's button counts the notes waiting and opens it`() {
        val heading = PaneHeading("claude in work", notes = 2)
        compose.setContent { PaneScreen(heading, PaneUiState(text = "$ "), draft, actions) }
        compose
            .onNodeWithContentDescription("Notepad, 2 notes waiting")
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
            .performClick()
        compose.onNodeWithText("2", useUnmergedTree = true).assertExists()
        assertEquals(listOf<Any>("notes"), asked)
    }

    @Test
    fun `without notes waiting the button carries no number`() {
        show(PaneUiState(text = "$ "))
        compose.onNodeWithContentDescription("Notepad, 0 notes waiting").assertExists()
        compose.onNodeWithText("0", useUnmergedTree = true).assertDoesNotExist()
    }

    @Test
    fun `the count of sessions that wait elsewhere goes to the next, a 48 dp target, the pane keeps its height`() {
        val waiting = waitingAfter(WAITING_STATE, null, "android4-review")
        val heading = PaneHeading("zsh in android-fenster", SPLIT, 1u, waiting = waiting)
        compose.setContent { PaneScreen(heading, PaneUiState(text = "$ "), draft, actions) }
        compose
            .onNodeWithContentDescription("3 other sessions wait for you: go to review")
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
            .performClick()
        compose.onNodeWithText("3", useUnmergedTree = true).assertExists()
        assertEquals(listOf<Any>("next waiting"), asked)
        // In the bar: the tabs, and the pane under them, start under its 48 dp, as without the count.
        assertEquals(48.dp, compose.onNodeWithTag(TABS_TAG).getUnclippedBoundsInRoot().top)
    }

    @Test
    fun `nothing waits elsewhere, no count`() {
        val heading = PaneHeading("zsh in android-fenster", SPLIT, 1u)
        compose.setContent { PaneScreen(heading, PaneUiState(text = "$ "), draft, actions) }
        compose.onNodeWithContentDescription("wait for you", substring = true).assertDoesNotExist()
        assertEquals(48.dp, compose.onNodeWithTag(TABS_TAG).getUnclippedBoundsInRoot().top)
    }

    @Test
    fun `switched off, it says so and switches it on`() {
        show(PaneUiState(text = "$ ", phoneSize = false))
        compose.onNodeWithContentDescription("Phone size").assertIsOff().performClick()
        assertEquals(listOf<Any>("phone size on"), asked)
    }

    @Test
    fun `back goes back`() {
        show(PaneUiState(text = ""))
        compose.onNodeWithContentDescription("Back").performClick()
        assertEquals(1, backs)
    }

    @Test
    fun `the menu splits the pane beside, below, or opens a window`() {
        showIn(pane = 1, layout = false)
        val items =
            listOf(
                "New pane beside" to PaneSplit.BESIDE,
                "New pane below" to PaneSplit.BELOW,
                "New window" to PaneSplit.WINDOW,
            )
        for ((item, how) in items) {
            compose.onNodeWithContentDescription("Windows and panes").performClick()
            compose.onNodeWithText(item).performClick()
            assertEquals(PaneChange.Split(how), asked.last())
        }
    }

    @Test
    fun `a keeper's menu opens its answers, another session's has no such entry`() {
        showIn(pane = 1, session = SPLIT.copy(keeper = true), layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("Answers").performClick()
        assertEquals(listOf<Any>("answers"), asked)
    }

    @Test
    fun `no answers in the menu of a session that is no keeper`() {
        showIn(pane = 1, layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("New window").assertExists()
        compose.onNodeWithText("Answers").assertDoesNotExist()
    }

    @Test
    fun `closing a pane asks first, by its program, and nothing closes without yes`() {
        showIn(pane = 1, layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("Close pane…").performClick()
        compose.onNodeWithText("Close the pane of zsh?").assertExists()
        compose.onNodeWithText("Cancel").performClick()
        compose.onNodeWithText("Close the pane of zsh?").assertDoesNotExist()
        assertEquals(emptyList<Any>(), asked)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("Close pane…").performClick()
        compose.onNodeWithText("Close").performClick()
        assertEquals(listOf<Any>(PaneChange.Shut(CloseTarget.Pane(1u))), asked)
    }

    @Test
    fun `closing a window names the agents that end with it`() {
        showIn(pane = 1, layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("Close window…").performClick()
        compose.onNodeWithText("Close window 1?").assertExists()
        compose.onNodeWithText("What runs there ends, agents included: claude.").assertExists()
        compose.onNodeWithText("Close").performClick()
        assertEquals(listOf<Any>(PaneChange.Shut(CloseTarget.Window(1u))), asked)
    }

    @Test
    fun `the last window is offered as closing the session, by its name`() {
        val alone = SPLIT.copy(panes = SPLIT.panes.filter { it.window.toInt() == 1 })
        showIn(pane = 1, session = alone, layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("Close window…").performClick()
        compose.onNodeWithText("Close session android-fenster?").assertExists()
        val said =
            "It is the session's last: closing it closes the session. " +
                "What runs there ends, agents included: claude."
        compose.onNodeWithText(said).assertExists()
        compose.onNodeWithText("Close session").performClick()
        assertEquals(listOf<Any>(PaneChange.Shut(CloseTarget.Session)), asked)
    }

    @Test
    fun `while a change is on its way the menu waits, and a failed one says so`() {
        compose.setContent {
            val heading =
                PaneHeading(
                    "zsh in android-fenster",
                    SPLIT,
                    1u,
                    change = Changes(changing = true, problem = Problem.TooOld),
                )
            PaneScreen(heading, PaneUiState(text = "$ "), draft, actions)
        }
        compose.onNodeWithContentDescription("Windows and panes").assertIsNotEnabled()
        compose.onNodeWithText("Not done: The imkr on the machine is too old for this: update it there.").assertExists()
    }

    @Test
    fun `the last pane is offered as closing the session too`() {
        val alone = SPLIT.copy(panes = SPLIT.panes.filter { it.id == 1uL })
        showIn(pane = 1, session = alone, layout = false)
        compose.onNodeWithContentDescription("Windows and panes").performClick()
        compose.onNodeWithText("Close pane…").performClick()
        compose.onNodeWithText("Close session android-fenster?").assertExists()
        compose.onNodeWithText("Close session").performClick()
        assertEquals(listOf<Any>(PaneChange.Shut(CloseTarget.Session)), asked)
    }
}

/** Steps of a drag a test measures over. */
private const val DRAG_STEPS = 20
