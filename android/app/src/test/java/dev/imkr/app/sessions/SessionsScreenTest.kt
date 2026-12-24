@file:OptIn(ExperimentalCoroutinesApi::class)

package dev.imkr.app.sessions

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertHeightIsEqualTo
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertTouchHeightIsEqualTo
import androidx.compose.ui.test.assertTouchWidthIsEqualTo
import androidx.compose.ui.test.assertWidthIsEqualTo
import androidx.compose.ui.test.click
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isSelectable
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.imkr.app.FakeClient
import dev.imkr.app.FakeFoldStore
import dev.imkr.app.KEEPER_THEN_SESSION
import dev.imkr.app.NOTHING_WAITS
import dev.imkr.app.STATE
import dev.imkr.app.WAITING_STATE
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Problem
import dev.imkr.app.markedLater
import dev.imkr.app.pane
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.session
import dev.imkr.app.start.Launch
import dev.imkr.app.update.Refusal
import dev.imkr.app.update.Release
import dev.imkr.app.update.UpdateProblem
import dev.imkr.app.update.UpdateState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.StartedSession

@RunWith(RobolectricTestRunner::class)
class SessionsScreenTest {
    @get:Rule val compose = createComposeRule()

    private var refreshed = 0
    private val opened = mutableListOf<Pair<PaneAddress, String>>()
    private val folded = mutableListOf<Pair<String, Boolean>>()
    private val settingsFor = mutableListOf<String>()
    private val boards = mutableListOf<Pair<String?, String>>()
    private val marks = mutableListOf<Pair<String, Boolean>>()
    private val closes = mutableListOf<String>()
    private val answers = mutableListOf<Pair<String?, String>>()
    private val opens = mutableListOf<Launch>()
    private var newSessions = 0
    private val filters = mutableListOf<ListFilter>()
    private val updates = mutableListOf<Release>()
    private var cancelled = 0

    private val actions =
        object : SessionsActions {
            override fun answers(
                host: String?,
                session: String,
            ) {
                answers += host to session
            }

            override fun openLaunch(launch: Launch) {
                opens += launch
            }

            override fun dropLaunch(launch: Launch) = Unit

            override fun close(session: Session) {
                closes += session.name
            }

            override fun newSession() {
                newSessions++
            }

            override fun refresh() {
                refreshed++
            }

            override fun open(
                at: PaneAddress,
                label: String,
            ) {
                opened += at to label
            }

            override fun fold(
                key: String,
                open: Boolean,
            ) {
                folded += key to open
            }

            override fun questions(
                host: String?,
                session: String,
            ) {
                boards += host to session
            }

            override fun settings(device: String) {
                settingsFor += device
            }

            override fun filter(filter: ListFilter) {
                filters += filter
            }

            override fun update(release: Release) {
                updates += release
            }

            override fun cancelUpdate() {
                cancelled++
            }

            override fun later(
                session: Session,
                on: Boolean,
            ) {
                marks += session.name to on
            }
        }

    private fun show(state: SessionsUiState) {
        compose.setContent { SessionsScreen(SessionsBar("codingmachine", "Pixel 8"), state, actions) }
    }

    private fun shut(said: String) =
        hasContentDescription(said) and SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "shut")

    private fun open(said: String) =
        hasContentDescription(said) and SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "open")

    /** The colour of the session [name]'s name in its row. */
    private fun nameTone(name: String): Color {
        val row = compose.onNode(hasText(name) and hasClickAction()).fetchSemanticsNode()
        val text = row.config[SemanticsProperties.Text].first { it.text == name }
        val style = text.spanStyles.single { it.start == 0 }
        return style.item.color
    }

    private fun scrollTo(said: String) {
        compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasContentDescription(said))
    }

    @Test
    fun `machines, keepers and their bees as the sidebar lists them`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNode(open("⌂ codingmachine")).assertExists()
        // The keeper first with its question, then its bee and that bee's own bee,
        // each with an arrow to fold it; the tree lines say what hangs under what.
        compose.onNodeWithText("imkr").assertExists()
        compose.onNodeWithContentDescription("1 open question of imkr").assertExists()
        compose.onNodeWithText("android4-design").assertExists()
        for (name in listOf("imkr", "android4-design", "android4-review")) {
            scrollTo("Session $name")
            compose.onNode(open("Session $name")).assertExists()
        }
        compose.onNodeWithText("android4-review").assertExists()
        scrollTo("claude in android4-design, waiting, for 2 minutes")
        compose.onNodeWithContentDescription("claude in android4-design, waiting, for 2 minutes").assertExists()
        scrollTo("codex in android4-review, idle, for 1 hour")
        compose.onNodeWithContentDescription("codex in android4-review, idle, for 1 hour").assertExists()
        scrollTo("codex in notes, failed, for 9 seconds")
        compose.onNodeWithText("by desktop:imker/0").assertExists()
        scrollTo("⇄ laptop")
        compose.onNode(open("⇄ laptop")).assertExists()
        scrollTo("⇄ kiserver, no sessions")
        // Off: shut, greyed, and said so.
        compose.onNode(shut("⇄ desktop, off")).assertExists()
        compose.onNode(open("⇄ kiserver, no sessions")).assertExists()
    }

    @Test
    fun `a keeper's row opens its answers, with or without a question, a bee's has no such button`() {
        show(SessionsUiState.Shown(NOTHING_WAITS))
        compose.onNodeWithContentDescription("Answers of imkr").performClick()
        compose.onNodeWithContentDescription("Answers of android4-design").assertDoesNotExist()
        assertEquals(listOf<Pair<String?, String>>(null to "imkr"), answers)
    }

    @Test
    fun `the answers button is right behind the keeper's name, a long name is cut before it`() {
        fun keeper(name: String) =
            NOTHING_WAITS.machines
                .first()
                .sessions
                .first { it.keeper }
                .copy(name = name)
        val home = NOTHING_WAITS.machines.first()
        val long = "a-keeper-with-a-name-longer-than-any-phone-is-wide-and-longer"
        val state = NOTHING_WAITS.copy(machines = listOf(home.copy(sessions = listOf(keeper("hive"), keeper(long)))))
        show(SessionsUiState.Shown(state))

        fun name(of: String) = compose.onNodeWithText(of, useUnmergedTree = true).getUnclippedBoundsInRoot()

        fun button(of: String) = compose.onNodeWithContentDescription("Answers of $of").getUnclippedBoundsInRoot()
        val gap = button("hive").left - name("hive").right
        assertTrue("$gap", gap in 0.dp..4.dp)
        val screen = compose.onRoot().getUnclippedBoundsInRoot()
        // Behind the name, not at the row's end with the dots.
        assertTrue("${button("hive")} $screen", button("hive").right < screen.right / 2)
        assertTrue("${button(long)} $screen", button(long).right < screen.right)
        assertTrue("${button(long)} ${name(long)}", button(long).left >= name(long).right)
    }

    @Test
    fun `without the answers button no keeper has one`() {
        show(SessionsUiState.Shown(NOTHING_WAITS).withAnswers(false))
        compose.onNodeWithText("imkr", useUnmergedTree = true).assertExists()
        compose.onNodeWithContentDescription("Answers of imkr").assertDoesNotExist()
    }

    @Test
    fun `a session started in the background is listed, not one its form still waits for`() {
        val asked = NewSession("laptop", "~/site", null, SessionStarts.AGENT, null)
        val waited = Launch(1, asked.copy(name = "waited"), "laptop", 0)
        val left = Launch(2, asked, "laptop", 0, left = true)
        val through = Answer.Ok(StartedSession("laptop", "api", 0u, asking = true, sent = false))
        val asks = Launch(3, asked, "laptop", 0, left = true, outcome = through)
        show(SessionsUiState.Shown(STATE).withLaunches(listOf(waited, left, asks)))
        compose.onNodeWithText("Starting site").assertExists()
        compose.onNodeWithText("Starting waited").assertDoesNotExist()
        compose.onNodeWithText("api asks you something first").performClick()
        assertEquals(listOf(asks), opens)
    }

    /** Shut, a machine and a keeper say in words what goes on under them, the marks themselves are not read. */
    @Test
    fun `shut rows say what works and waits under them`() {
        val folds = mapOf("machine:laptop" to false, "session::imkr" to false)
        show(SessionsUiState.Shown(STATE, folds = folds))
        compose.onNode(shut("⇄ laptop, Under it: 1 failed, 1 done")).assertExists()
        compose.onNodeWithContentDescription("Under it: 1 waiting").assertExists()
        compose.onNode(hasText("◆1", substring = true)).assertDoesNotExist()
    }

    @Test
    fun `a session, a bee and a window each say what they are`() {
        show(SessionsUiState.Shown(STATE))
        // The keeper has a hive, the two under it are bees, the session on the laptop a
        // terminal: one symbol each, the keeper without a flag beside its hive.
        val keeper = "Keeper, runs bees"
        val bee = "Bee, started by the session above"
        compose.onNode(hasText("imkr", substring = true) and hasContentDescription(keeper)).assertExists()
        compose.onNode(hasText("imkr", substring = true) and hasContentDescription("Session")).assertDoesNotExist()
        compose.onAllNodes(hasText("⚑", substring = true)).assertCountEquals(0)
        compose.onNode(hasText("android4-design", substring = true) and hasContentDescription(bee)).assertExists()
        val notKeeper = hasText("android4-design", substring = true) and hasContentDescription(keeper)
        compose.onNode(notKeeper).assertDoesNotExist()
        // A keeper's name in honey, a bee's in the text's own colour, as in 0.21.188.
        assertEquals(Color(0xFFFABE00), nameTone("imkr"))
        assertEquals(Color.Unspecified, nameTone("android4-design"))
        scrollTo("Session android4-review")
        compose.onNode(hasText("android4-review", substring = true) and hasContentDescription(bee)).assertExists()
        scrollTo("Session site")
        compose.onNode(hasText("site", substring = true) and hasContentDescription("Session")).assertExists()
        compose.onNode(hasScrollToIndexAction()).performScrollToIndex(0)
        // Its panes hang under their windows: window 1 holds the agent, window 2 the shell.
        compose.onNodeWithContentDescription("Window 1 imkr, 1 pane").assertExists()
        compose.onNodeWithContentDescription("Window 2 imkr, 1 pane").assertExists()
        compose.onNodeWithText("1 world", substring = true).assertDoesNotExist()
    }

    @Test
    fun `a long press marks a session for later, and nothing is opened`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithText("Later at the computer").assertDoesNotExist()
        compose.onNode(hasText("android4-design") and hasClickAction()).performTouchInput { longClick() }
        compose.onNodeWithText("Later at the computer").performClick()
        assertEquals(listOf("android4-design" to true), marks)
        assertEquals(emptyList<Pair<PaneAddress, String>>(), opened)
        compose.onNodeWithText("Later at the computer").assertDoesNotExist()
    }

    @Test
    fun `a marked session shows its mark, and the long press takes it off`() {
        show(SessionsUiState.Shown(STATE.markedLater("imkr")))
        compose.onNodeWithContentDescription("Marked for later at the computer, from pixel").assertExists()
        compose.onNode(hasText("imkr") and hasClickAction()).performTouchInput { longClick() }
        compose.onNodeWithText("Later at the computer").assertDoesNotExist()
        compose.onNodeWithText("Not later any more").performClick()
        assertEquals(listOf("imkr" to false), marks)
    }

    @Test
    fun `a mark that failed says so over the list`() {
        show(SessionsUiState.Shown(STATE, markProblem = Problem.TooOld))
        val said = "Not marked: The imkr on the machine is too old for this: update it there."
        compose.onNodeWithText(said).assertExists()
        compose.onNodeWithText("Not up to date", substring = true).assertDoesNotExist()
    }

    @Test
    fun `a window opens its agent's pane`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithContentDescription("Window 1 imkr, 1 pane").performClick()
        compose.onNodeWithContentDescription("Window 2 imkr, 1 pane").performClick()
        assertEquals(
            listOf(PaneAddress(null, "imkr", 0u) to "claude in imkr", PaneAddress(null, "imkr", 1u) to "zsh in imkr"),
            opened,
        )
    }

    @Test
    fun `rows are 40 dp, the arrow is narrow and a tap beside it still folds`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithText("imkr").assertHeightIsEqualTo(40.dp)
        val arrow = compose.onNode(open("Session android4-design"))
        arrow
            .assertWidthIsEqualTo(32.dp)
            .assertHeightIsEqualTo(40.dp)
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
        // 6 dp right of the arrow, over the row: within its 48 dp target, nearer it than anything.
        arrow.performTouchInput { click(Offset(width + 6.dp.toPx(), centerY)) }
        assertEquals(listOf("session::android4-design" to false), folded)
        assertEquals(emptyList<Pair<PaneAddress, String>>(), opened)
        // Further right the row's own tap opens the session's agent.
        arrow.performTouchInput { click(Offset(width + 24.dp.toPx(), centerY)) }
        assertEquals(listOf("session::android4-design" to false), folded)
        assertEquals(listOf(PaneAddress(null, "android4-design", 0u)), opened.map { it.first })
    }

    // Real text metrics: without them Robolectric's text is no line high.
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test
    fun `a session's windows and panes are denser than its row, and a tap at a row's edge is on that row`() {
        show(SessionsUiState.Shown(STATE))
        // A session keeps its row; a window and a one-line pane are lower; a pane with its title is its two
        // lines high (18 and 16 dp here) and 2 dp above and below, no longer lifted to a session's 40 dp.
        compose.onNodeWithText("imkr").assertHeightIsEqualTo(40.dp)
        compose.onNodeWithText("android4-design").assertHeightIsEqualTo(40.dp)
        val window = compose.onNodeWithContentDescription("Window 2 imkr, 1 pane").assertHeightIsEqualTo(32.dp)
        val shell = compose.onNodeWithContentDescription("zsh in imkr").assertHeightIsEqualTo(32.dp)
        val agent =
            compose.onNodeWithContentDescription("claude in imkr", substring = true).assertHeightIsEqualTo(38.dp)
        // Each tap 1 dp inside an edge whose neighbour opens something else: the agent's pane over window 2,
        // window 2 under it, the shell over the next session, that session under the shell.
        agent.performTouchInput { click(Offset(centerX, height - 1.dp.toPx())) }
        window.performTouchInput { click(Offset(centerX, 1.dp.toPx())) }
        shell.performTouchInput { click(Offset(centerX, height - 1.dp.toPx())) }
        compose
            .onNode(hasText("android4-design") and hasClickAction())
            .performTouchInput { click(Offset(width * 0.75f, 1.dp.toPx())) }
        assertEquals(
            listOf(
                PaneAddress(null, "imkr", 0u),
                PaneAddress(null, "imkr", 1u),
                PaneAddress(null, "imkr", 1u),
                PaneAddress(null, "android4-design", 0u),
            ),
            opened.map { it.first },
        )
        assertEquals(emptyList<Pair<String, Boolean>>(), folded)
    }

    /**
     * A machine's session after an open keeper stands [GAP] below the keeper's last pane, its bees none below
     * what is above them. A tap in the gap opens nothing: not the pane above, not the session below, though
     * both are nearer than 24 dp; a tap on the session's own top edge still opens it. Real text metrics:
     * without them Robolectric's text is no line high.
     */
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test
    fun `a gap sets a machine's next session apart and opens nothing`() {
        show(SessionsUiState.Shown(KEEPER_THEN_SESSION))
        compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("web") and hasClickAction())
        val web = compose.onNode(hasText("web") and hasClickAction())
        val above = compose.onNodeWithContentDescription("codex in android4-review", substring = true)
        val gap = web.getUnclippedBoundsInRoot().top - above.getUnclippedBoundsInRoot().bottom
        assertEquals(GAP, gap)
        // A bee follows what is above it directly.
        val bee = compose.onNode(hasText("android4-review") and hasClickAction()).getUnclippedBoundsInRoot()
        val beeAbove = compose.onNodeWithContentDescription("zsh in android4-design").getUnclippedBoundsInRoot()
        assertEquals(0.dp, bee.top - beeAbove.bottom)
        // 2 dp into the gap from either side, then 1 dp inside the session's row.
        above.performTouchInput { click(Offset(centerX, height + 2.dp.toPx())) }
        web.performTouchInput { click(Offset(width * 0.75f, -2.dp.toPx())) }
        assertEquals(emptyList<Pair<PaneAddress, String>>(), opened)
        web.performTouchInput { click(Offset(width * 0.75f, 1.dp.toPx())) }
        assertEquals(listOf(PaneAddress(null, "web", 6u)), opened.map { it.first })
        assertEquals(emptyList<Pair<String, Boolean>>(), folded)
    }

    /** Under a shut keeper the next session stands close, as before the gap. */
    @Test
    fun `after a shut session the next one has no gap`() {
        val keeper = Folds.session(KEEPER_THEN_SESSION.machines[0].sessions[0]).first
        show(SessionsUiState.Shown(KEEPER_THEN_SESSION, folds = mapOf(keeper to false)))
        val imkr = compose.onNode(hasText("imkr") and hasClickAction()).getUnclippedBoundsInRoot()
        val web = compose.onNode(hasText("web") and hasClickAction()).getUnclippedBoundsInRoot()
        assertEquals(0.dp, web.top - imkr.bottom)
    }

    @Test
    fun `a keeper's question mark is a 48 dp target that opens its board`() {
        show(SessionsUiState.Shown(STATE))
        val mark = compose.onNodeWithContentDescription("1 open question of imkr")
        mark
            .assertHasClickAction()
            .assertTouchHeightIsEqualTo(48.dp)
            .assertTouchWidthIsEqualTo(48.dp)
            .assertIsDisplayed()
        // A button, said as one; a tap at its very edge opens the board too.
        mark.assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
        mark.performTouchInput { click(Offset(1.dp.toPx(), centerY)) }
        assertEquals(listOf<Pair<String?, String>>(null to "imkr"), boards)
        // Opening the board opens no pane, and sessions without questions have no mark.
        assertEquals(emptyList<Pair<PaneAddress, String>>(), opened)
        compose.onNodeWithContentDescription("open question of android4-design", substring = true).assertDoesNotExist()
    }

    @Test
    fun `a pane opens with its machine, session and number`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithContentDescription("zsh in imkr").performClick()
        // A session's line opens its agent.
        compose.onNodeWithText("android4-design").performClick()
        scrollTo("codex in notes, failed, for 9 seconds")
        compose.onNodeWithContentDescription("codex in notes, failed, for 9 seconds").performClick()
        assertEquals(
            listOf(
                PaneAddress(null, "imkr", 1u) to "zsh in imkr",
                PaneAddress(null, "android4-design", 0u) to "claude in android4-design",
                PaneAddress("laptop", "notes", 5u) to "codex in notes",
            ),
            opened,
        )
    }

    @Test
    fun `closed sessions start shut in a group of their own`() {
        show(SessionsUiState.Shown(STATE))
        scrollTo("Closed (5)")
        compose.onNode(shut("Closed (5)")).performClick()
        compose.onNodeWithText("apple-shell", substring = true).assertDoesNotExist()
        assertEquals(listOf("closed:codingmachine" to true), folded)
    }

    @Test
    fun `an open closed group lists them, a shut machine nothing`() {
        show(SessionsUiState.Shown(STATE, folds = mapOf("closed:codingmachine" to true, "machine:laptop" to false)))
        compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("web-port", substring = true))
        compose.onNodeWithText("◌ apple-shell").assertExists()
        compose.onNode(shut("⇄ laptop, Under it: 1 failed, 1 done")).assertExists()
        compose.onNodeWithContentDescription("codex in notes, failed, for 9 seconds").assertDoesNotExist()
    }

    @Test
    fun `what was folded stays folded after a restart`() {
        val store = FakeFoldStore()
        val client = FakeClient()

        fun started() = SessionsViewModel(client, UnconfinedTestDispatcher(), store, STATE.version)
        var vm by mutableStateOf(started())
        compose.setContent {
            val state by vm.state.collectAsStateWithLifecycle()
            val actions =
                object : SessionsActions by actions {
                    override fun fold(
                        key: String,
                        open: Boolean,
                    ) = vm.fold(key, open)
                }
            SessionsScreen(SessionsBar("codingmachine", "Pixel 8"), state, actions)
        }
        compose.onNode(open("⌂ codingmachine")).performClick()
        compose.onNode(shut(HOME_SHUT)).assertExists()
        compose.onNode(hasText("imkr", substring = true)).assertDoesNotExist()
        compose.runOnIdle { vm = started() }
        compose.waitForIdle()
        // A new screen with a new view model, the same preferences: still shut.
        compose.onNode(shut(HOME_SHUT)).assertExists()
        compose.onNode(hasText("imkr", substring = true)).assertDoesNotExist()
        assertEquals(mapOf("machine:codingmachine" to false), store.stored)
    }

    @Test
    fun `a shut session hides its panes and its bees, and stays shut after a restart`() {
        val store = FakeFoldStore()
        val client = FakeClient()

        fun started() = SessionsViewModel(client, UnconfinedTestDispatcher(), store, STATE.version)
        var vm by mutableStateOf(started())
        compose.setContent {
            val state by vm.state.collectAsStateWithLifecycle()
            val actions =
                object : SessionsActions by actions {
                    override fun fold(
                        key: String,
                        open: Boolean,
                    ) = vm.fold(key, open)
                }
            SessionsScreen(SessionsBar("codingmachine", "Pixel 8"), state, actions)
        }
        val bee = "claude in android4-design, waiting, for 2 minutes"
        compose
            .onNode(open("Session android4-design"))
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
            .performClick()
        compose.onNode(shut("Session android4-design")).assertExists()
        compose.onNodeWithContentDescription(bee).assertDoesNotExist()
        compose.onNodeWithText("android4-review").assertDoesNotExist()
        // Its keeper and that keeper's panes stay.
        compose.onNodeWithText("imkr").assertExists()
        compose.onNodeWithContentDescription("zsh in imkr").assertExists()
        compose.runOnIdle { vm = started() }
        compose.waitForIdle()
        // A new screen with a new view model, the same preferences: still shut.
        compose.onNode(shut("Session android4-design")).assertExists()
        compose.onNodeWithText("android4-review").assertDoesNotExist()
        assertEquals(mapOf("session::android4-design" to false), store.stored)
        compose.onNode(shut("Session android4-design")).performClick()
        scrollTo(bee)
        compose.onNodeWithContentDescription(bee).assertExists()
        scrollTo("Session android4-review")
        compose.onNodeWithText("android4-review").assertExists()
    }

    @Test
    fun `a shut keeper hides its bees down to the deepest`() {
        show(SessionsUiState.Shown(STATE, folds = mapOf("session::imkr" to false)))
        compose.onNode(shut("Session imkr")).assertExists()
        compose.onNodeWithText("android4-design").assertDoesNotExist()
        compose.onNodeWithText("android4-review").assertDoesNotExist()
        compose.onNodeWithContentDescription("zsh in imkr").assertDoesNotExist()
        compose.onNode(open("⇄ laptop")).assertExists()
    }

    @Test
    fun `a machine on a newer imkr updates the app from here, not in the browser`() {
        val links = mutableListOf<String>()
        val browser =
            object : UriHandler {
                override fun openUri(uri: String) {
                    links += uri
                }
            }
        compose.setContent {
            CompositionLocalProvider(LocalUriHandler provides browser) {
                val shown = SessionsUiState.Shown(STATE, update = Release(0, 21, 153))
                SessionsScreen(SessionsBar("codingmachine", "Pixel 8"), shown, actions)
            }
        }
        compose.onNodeWithText("The machine runs imkr 0.21.153: update the app").performClick()
        assertEquals(listOf(Release(0, 21, 153)), updates)
        assertEquals(emptyList<String>(), links)
    }

    @Test
    fun `a download shows how far it is and can be cancelled`() {
        val release = Release(0, 21, 153)
        showUpdating(UpdateState.Downloading(release, 42))
        compose.onNodeWithText("Downloading imkr 0.21.153: 42 %").assertExists()
        compose.onNodeWithText("update the app", substring = true).assertDoesNotExist()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(1, cancelled)
    }

    @Test
    fun `a refused download says why and can be retried`() {
        val release = Release(0, 21, 153)
        showUpdating(UpdateState.Failed(release, UpdateProblem.Refused(Refusal.ChecksumMismatch)))
        compose
            .onNodeWithText("The download does not match the release's checksum and was discarded.")
            .assertExists()
        compose.onNodeWithText("Try again").performClick()
        assertEquals(listOf(release), updates)
    }

    @Test
    fun `while Android installs, the hint says so`() {
        showUpdating(UpdateState.Installing(Release(0, 21, 153)))
        compose.onNodeWithText("Android is installing the new version…").assertExists()
    }

    private fun showUpdating(updating: UpdateState) {
        compose.setContent {
            val shown = SessionsUiState.Shown(STATE, update = Release(0, 21, 153), updating = updating)
            SessionsScreen(SessionsBar("codingmachine", "Pixel 8"), shown, actions)
        }
    }

    @Test
    fun `without a newer imkr there is no hint`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithText("update the app", substring = true).assertDoesNotExist()
        compose.onNode(open("⌂ codingmachine")).assertExists()
    }

    @Test
    fun `an unreachable machine can be retried`() {
        show(SessionsUiState.Failed(Problem.Unreachable("100.64.1.2", 7681, "nothing listens there")))
        compose.onNodeWithText("Cannot reach 100.64.1.2, port 7681: nothing listens there.").assertExists()
        compose.onNodeWithText("Try again").performClick()
        assertEquals(1, refreshed)
    }

    @Test
    fun `another certificate stops with what to do`() {
        show(SessionsUiState.Failed(Problem.WrongCertificate("192.168.1.20")))
        compose
            .onNodeWithText(
                "192.168.1.20 is not the machine this phone was paired with: it did not show the certificate " +
                    "from the pairing. If the machine got a new one (imkr remote rotate-cert), pair again; " +
                    "if not, someone may be in between.",
            ).assertExists()
    }

    @Test
    fun `stale sessions say why`() {
        show(SessionsUiState.Shown(STATE, problem = Problem.Server(500, "broken")))
        compose.onNodeWithText("Not up to date: The machine said: broken (HTTP 500).").assertExists()
        compose.onNode(open("⌂ codingmachine")).assertExists()
    }

    @Test
    fun `the settings get the name the machine uses now`() {
        // Paired as "Pixel 8", renamed on the machine to "handy" since.
        show(SessionsUiState.Shown(STATE.copy(device = "handy")))
        compose.onNodeWithContentDescription("Settings").performClick()
        assertEquals(listOf("handy"), settingsFor)
    }

    @Test
    fun `before the machine answers the settings get the name paired under`() {
        show(SessionsUiState.Loading)
        compose.onNodeWithContentDescription("Settings").performClick()
        assertEquals(listOf("Pixel 8"), settingsFor)
    }

    @Test
    fun `the bar is 48 dp high with one symbol, the settings, a 48 dp target`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithContentDescription("Notifications", substring = true).assertDoesNotExist()
        compose.onNodeWithContentDescription("Unpair").assertDoesNotExist()
        compose
            .onNodeWithContentDescription("Settings")
            .assertHasClickAction()
            .assertTouchWidthIsEqualTo(48.dp)
            .assertTouchHeightIsEqualTo(48.dp)
        // The list starts under a 48 dp bar, the 48 dp row of "Needs me" (and its own 8 dp of padding).
        assertEquals(104.dp, compose.onNode(open("⌂ codingmachine")).getUnclippedBoundsInRoot().top)
    }

    @Test
    fun `needs me counts what waits and switches the filter`() {
        show(SessionsUiState.Shown(WAITING_STATE))
        compose
            .onNodeWithContentDescription("Needs me: show only what waits for you, 3 sessions", substring = true)
            .assertIsNotSelected()
            .assertTouchHeightIsEqualTo(48.dp)
            .performClick()
        assertEquals(listOf(ListFilter(needsMe = true)), filters)
    }

    @Test
    fun `needs me on shows only what waits, on every machine`() {
        show(SessionsUiState.Shown(WAITING_STATE, filter = ListFilter(needsMe = true)))
        compose.onNodeWithContentDescription("Needs me", substring = true).assertIsSelected().performClick()
        assertEquals(listOf(ListFilter()), filters)
        compose.onNode(hasText("android4-design") and hasClickAction()).assertExists()
        // Below the fold of the small test screen: scrolled to.
        compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("review") and hasClickAction())
        compose.onNode(hasText("review") and hasClickAction()).assertExists()
        compose.onNode(hasScrollToIndexAction()).performScrollToIndex(0)
        // The keeper asks: it stays; its quiet bee's bee goes, as do the done and the failed one on laptop.
        compose.onNode(hasText("imkr") and hasClickAction()).assertExists()
        // Not in the list at all: scrolling to them finds nothing (not just below the fold).
        for (gone in listOf("android4-review", "site", "notes")) {
            val found =
                runCatching { compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText(gone)) }.isSuccess
            assertFalse(gone, found)
        }
        val kiserver = hasContentDescription("kiserver", substring = true)
        assertFalse(runCatching { compose.onNode(hasScrollToIndexAction()).performScrollToNode(kiserver) }.isSuccess)
    }

    @Test
    fun `needs me on leaves out the windows where nothing waits`() {
        show(SessionsUiState.Shown(WAITING_STATE, filter = ListFilter(needsMe = true)))
        compose.onNodeWithContentDescription("Window 1 android4-design", substring = true).assertExists()
        compose.onNodeWithContentDescription("Window 2 android4-design", substring = true).assertDoesNotExist()
        compose.onNodeWithContentDescription("Window 2 imkr", substring = true).assertDoesNotExist()
    }

    @Test
    fun `a machine chip shows that machine alone, All all of them, needs me stays as chosen`() {
        show(SessionsUiState.Shown(WAITING_STATE, filter = ListFilter(needsMe = true)))
        compose.onNode(hasText("All") and hasClickAction()).assertIsSelected()
        compose.onNode(hasText("laptop") and hasClickAction() and isSelectable()).assertIsNotSelected().performClick()
        assertEquals(listOf(ListFilter(needsMe = true, machine = "laptop")), filters)
    }

    @Test
    fun `on laptop alone, needs me counts laptop's and the list holds laptop only`() {
        show(SessionsUiState.Shown(WAITING_STATE, filter = ListFilter(machine = "laptop")))
        compose.onNode(hasText("laptop") and isSelectable()).assertIsSelected()
        compose.onNodeWithContentDescription("1 session", substring = true).assertExists()
        compose.onNode(open("⇄ laptop")).assertExists()
        compose.onNode(open("⌂ codingmachine")).assertDoesNotExist()
        compose.onNode(hasText("All") and hasClickAction()).performClick()
        assertEquals(listOf(ListFilter()), filters)
    }

    @Test
    fun `with one machine there are no machine chips`() {
        show(SessionsUiState.Shown(STATE.copy(machines = STATE.machines.take(1))))
        compose.onNode(hasText("All") and hasClickAction()).assertDoesNotExist()
        compose.onNodeWithContentDescription("Needs me", substring = true).assertExists()
    }

    @Test
    fun `needs me with nothing waiting says so and shows all again`() {
        show(SessionsUiState.Shown(NOTHING_WAITS, filter = ListFilter(needsMe = true, machine = "laptop")))
        compose.onNodeWithText("Nothing waits for you").assertExists()
        compose.onNodeWithText("Show all sessions").performClick()
        // The machine chosen stays.
        assertEquals(listOf(ListFilter(machine = "laptop")), filters)
    }

    @Test
    fun `needs me off, nothing waiting, the chip carries no number`() {
        show(SessionsUiState.Shown(NOTHING_WAITS))
        compose.onNodeWithContentDescription("0 sessions", substring = true).assertExists()
        compose.onNodeWithText("0", useUnmergedTree = true).assertDoesNotExist()
        compose.onNodeWithText("Nothing waits for you").assertDoesNotExist()
    }

    @Test
    fun `a long press on the settings symbol shows its name`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNodeWithContentDescription("Settings").performTouchInput { longClick() }
        compose.onNodeWithText("Settings").assertIsDisplayed()
        assertEquals(emptyList<String>(), settingsFor)
    }

    @Test
    fun `a long press closes a session after asking by its name, naming its agent`() {
        show(SessionsUiState.Shown(STATE))
        compose.onNode(hasText("android4-design") and hasClickAction()).performTouchInput { longClick() }
        compose.onNodeWithText("Close session…").performClick()
        compose.onNodeWithText("Close session android4-design?").assertExists()
        compose.onNodeWithText("Every program in it ends, the agent claude too.").assertExists()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(emptyList<String>(), closes)
        compose.onNode(hasText("android4-design") and hasClickAction()).performTouchInput { longClick() }
        compose.onNodeWithText("Close session…").performClick()
        compose.onNodeWithText("Close session").performClick()
        assertEquals(listOf("android4-design"), closes)
        assertEquals(emptyList<Pair<PaneAddress, String>>(), opened)
    }

    @Test
    fun `a session without an agent is closed with a plain question`() {
        val bare = session("bare", pane(0, "zsh", 1, "bare"))
        show(SessionsUiState.Shown(STATE.copy(machines = listOf(STATE.machines[0].copy(sessions = listOf(bare))))))
        compose.onNode(hasText("bare") and hasClickAction()).performTouchInput { longClick() }
        compose.onNodeWithText("Close session…").performClick()
        compose.onNodeWithText("Every program in it ends.").assertExists()
    }

    @Test
    fun `the bar opens the form for a new session, and a close that failed says so`() {
        show(SessionsUiState.Shown(STATE, closeProblem = Problem.TooOld))
        compose.onNodeWithContentDescription("New session").performClick()
        assertEquals(1, newSessions)
        val said = "Not closed: The imkr on the machine is too old for this: update it there."
        compose.onNodeWithText(said).assertExists()
    }
}

/** codingmachine of [STATE] shut, as a screen reader says it: what goes on there with it. */
private const val HOME_SHUT = "⌂ codingmachine, Under it: 1 open question, 1 waiting, 1 working"
