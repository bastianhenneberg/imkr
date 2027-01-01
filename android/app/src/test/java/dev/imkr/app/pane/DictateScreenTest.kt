package dev.imkr.app.pane

import android.Manifest
import android.view.View
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertTouchHeightIsEqualTo
import androidx.compose.ui.test.assertTouchWidthIsEqualTo
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import dev.imkr.app.LookFixture
import dev.imkr.app.core.Problem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey

@RunWith(RobolectricTestRunner::class)
class DictateScreenTest {
    @get:Rule val compose = createComposeRule()

    private val asked = mutableListOf<String>()

    private val actions =
        object : PaneActions {
            override fun answers() = Unit

            override fun change(change: PaneChange) = Unit

            override fun send(enter: Boolean) {
                asked += "send"
            }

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

            override fun notes() = Unit

            override fun nextWaiting() = Unit

            override fun dictate(step: DictateStep) {
                asked += step.toString()
            }
        }

    private val density get() = compose.density.density

    private val offered = DictationUi(offered = true, limitSeconds = 120)

    /** What the screen shows of dictation now: changed in place, the screen set up once. */
    private var dictation by mutableStateOf(DictationUi())
    private var shown = false

    private fun show(now: DictationUi) {
        dictation = now
        if (!shown) {
            shown = true
            compose.setContent {
                val state = PaneUiState(text = "$ ", dictation = dictation)
                PaneScreen(PaneHeading("claude in work"), state, TextFieldState(), actions)
            }
        }
        compose.waitForIdle()
    }

    private fun allowMicrophone() {
        shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(Manifest.permission.RECORD_AUDIO)
    }

    /** Past the slides the button locks and cancels at (56 and 80 dp), in pixels. */
    private val lockSlidePx get() = 64 * density
    private val cancelSlidePx get() = 90 * density

    @Test
    fun `without a service at the machine there is no microphone`() {
        show(DictationUi())
        compose.onNodeWithTag(DICTATE_TAG).assertDoesNotExist()
    }

    @Test
    fun `held it records, let go it stops, and a tap still lands within 48 dp`() {
        allowMicrophone()
        show(offered)
        val microphone = compose.onNodeWithTag(DICTATE_TAG)
        microphone.assertTouchWidthIsEqualTo(48.dp).assertTouchHeightIsEqualTo(48.dp)
        microphone.performTouchInput {
            down(center)
            advanceEventTime(800)
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("Start", "Stop"), asked)
    }

    /** The system cancels the press as the app leaves (power key, home button): not a cancel by the user (#1917). */
    @Test
    fun `a press taken away keeps what was said, only sliding left throws it away`() {
        allowMicrophone()
        show(offered)
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput {
            down(center)
            advanceEventTime(300)
            cancel()
        }
        compose.waitForIdle()
        assertEquals(listOf("Start", "Leave"), asked)
    }

    /**
     * Held while it leaves the screen (another finger switched the input): no recording runs on
     * unseen, and what was said so far goes into the draft.
     */
    @Test
    fun `held while the microphone goes away, the recording ends and is kept`() {
        allowMicrophone()
        show(offered)
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput { down(center) }
        compose.waitForIdle()
        show(DictationUi())
        assertEquals(listOf("Start", "Leave"), asked)
    }

    @Test
    fun `without the permission a press records nothing`() {
        show(offered)
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput {
            down(center)
            advanceEventTime(800)
            up()
        }
        compose.waitForIdle()
        assertEquals(emptyList<String>(), asked)
    }

    @Test
    fun `slid up while held it locks, and letting go then does not stop it`() {
        allowMicrophone()
        show(offered)
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput {
            down(center)
            advanceEventTime(300)
            repeat(SLIDE_STEPS) {
                moveBy(Offset(0f, -lockSlidePx / SLIDE_STEPS))
                advanceEventTime(20)
            }
            advanceEventTime(800)
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("Start", "Lock"), asked)
    }

    @Test
    fun `a tap starts it locked`() {
        allowMicrophone()
        show(offered)
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput {
            down(center)
            advanceEventTime(120)
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("Start", "Lock"), asked)
    }

    @Test
    fun `slid left while held it is thrown away`() {
        allowMicrophone()
        show(offered)
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput {
            down(center)
            advanceEventTime(300)
            repeat(SLIDE_STEPS) {
                moveBy(Offset(-cancelSlidePx / SLIDE_STEPS, 0f))
                advanceEventTime(20)
            }
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("Start", "Cancel"), asked)
    }

    @Test
    fun `held an open lock shows, locked a shut lock with a stop and a cancel button`() {
        allowMicrophone()
        show(offered.copy(phase = DictationPhase.Recording))
        compose.onNodeWithTag(DICTATE_HELD_TAG).assertExists()
        compose.onNodeWithTag(DICTATE_LOCKED_TAG).assertDoesNotExist()
        compose.onNodeWithTag(DICTATE_CANCEL_TAG).assertDoesNotExist()
        show(offered.copy(phase = DictationPhase.Recording, locked = true, seconds = 7))
        compose.onNodeWithTag(DICTATE_LOCKED_TAG).assertExists()
        compose.onNodeWithTag(DICTATE_HELD_TAG).assertDoesNotExist()
        compose.onNodeWithText("Listening 0:07, locked: stop to send").assertExists()
        compose.onNodeWithContentDescription("Stop dictating and send").assertExists()
        compose.onNodeWithTag(DICTATE_TAG).performTouchInput {
            down(center)
            advanceEventTime(80)
            up()
        }
        compose.waitForIdle()
        assertEquals(listOf("Stop"), asked)
        compose.onNodeWithContentDescription("Cancel dictating").performClick()
        assertEquals(listOf("Stop", "Cancel"), asked)
    }

    /** Held, a pill over the microphone shows the way to lock, as in chat apps (#11649). */
    @Test
    fun `held, a lock hint shows over the microphone, and is gone once locked, let go or thrown away`() {
        allowMicrophone()
        val held = offered.copy(phase = DictationPhase.Recording)
        show(offered)
        compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertDoesNotExist()
        show(held)
        val hint = compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertExists().fetchSemanticsNode()
        val microphone = compose.onNodeWithTag(DICTATE_TAG).fetchSemanticsNode()
        val gap = LOCK_HINT_GAP.value * density
        assertEquals(microphone.positionOnScreen.y - gap, hint.positionOnScreen.y + hint.size.height, 1f)
        assertEquals(
            microphone.positionOnScreen.x + microphone.size.width / 2f,
            hint.positionOnScreen.x + hint.size.width / 2f,
            1f,
        )
        assertEquals(LOCK_HINT_HEIGHT.value * density, hint.size.height.toFloat(), 1f)
        // The line over the input ends before the hint: no word runs under it.
        val line = compose.onNodeWithTag(DICTATE_LINE_TAG).fetchSemanticsNode()
        assertTrue(line.positionOnScreen.x + line.size.width <= hint.positionOnScreen.x - gap + 1f)
        // Locked: the stop button and the cancel button say the rest.
        show(held.copy(locked = true))
        compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertDoesNotExist()
        // Let go: the text is on its way.
        show(held)
        compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertExists()
        show(offered.copy(phase = DictationPhase.Turning))
        compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertDoesNotExist()
        // Thrown away.
        show(held)
        compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertExists()
        show(offered)
        compose.onNodeWithTag(DICTATE_LOCK_HINT_TAG).assertDoesNotExist()
    }

    /** The slides and the lock hint measure what the iPhone app's do: mobile/look/look.txt. */
    @Test
    fun `the slides and the lock hint are the iPhone app's sizes`() {
        val sizes = LookFixture.sizes
        assertEquals(sizes.getValue("dictate-lock"), LOCK_SLIDE.value)
        assertEquals(sizes.getValue("dictate-cancel"), CANCEL_SLIDE.value)
        assertEquals(sizes.getValue("lock-hint-width"), LOCK_HINT_WIDTH.value)
        assertEquals(sizes.getValue("lock-hint-height"), LOCK_HINT_HEIGHT.value)
        assertEquals(sizes.getValue("lock-hint-gap"), LOCK_HINT_GAP.value)
    }

    @Test
    fun `a screen reader starts it locked with one activation and stops it with the next`() {
        allowMicrophone()
        show(offered)
        compose.onNodeWithContentDescription(DICTATE).performSemanticsAction(SemanticsActions.OnClick)
        show(offered.copy(phase = DictationPhase.Recording, locked = true))
        compose.onNodeWithContentDescription("Stop dictating and send").performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(listOf("Start", "Lock", "Stop"), asked)
    }

    @Test
    fun `the line over the input says what dictation does and what went wrong`() {
        show(offered.copy(phase = DictationPhase.Recording))
        compose.onNodeWithText("Listening 0:00: release to send, left to cancel").assertExists()
        show(offered.copy(phase = DictationPhase.Turning))
        compose.onNodeWithText("Turning speech into text…").assertExists()
        val failed = "the speech-to-text service at 127.0.0.1:8092 failed (502)"
        show(offered.copy(problem = Problem.Server(502, failed)))
        compose.onNodeWithText("The machine said: $failed (HTTP 502).").assertExists()
        show(offered.copy(note = DictationNote.RefusedForGood))
        compose.onNodeWithText("allow it for imkr in Android's settings", substring = true).assertExists()
        show(offered.copy(note = DictationNote.LimitReached))
        compose.onNodeWithText("Stopped at 2 minutes: the text so far is in the field.").assertExists()
    }

    /** The screen timeout locked the phone mid-dictation and the text was gone (#1917). */
    @Test
    fun `while it records the screen stays on, and leaving the app sends what was said`() {
        allowMicrophone()
        val owner =
            object : LifecycleOwner {
                val registry = LifecycleRegistry.createUnsafe(this)
                override val lifecycle: Lifecycle get() = registry
            }
        owner.registry.currentState = Lifecycle.State.RESUMED
        lateinit var view: View
        dictation = offered
        compose.setContent {
            view = LocalView.current
            CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                val state = PaneUiState(text = "$ ", dictation = dictation)
                PaneScreen(PaneHeading("claude in work"), state, TextFieldState(), actions)
            }
        }

        fun screenOn(now: DictationUi): Boolean {
            dictation = now
            compose.waitForIdle()
            return compose.runOnIdle { view.keepScreenOn }
        }
        val recording = offered.copy(phase = DictationPhase.Recording, locked = true)
        assertFalse(screenOn(offered))
        assertTrue(screenOn(recording))
        // Stopped or cancelled: the text is on its way, or nothing is; the screen may go off again.
        assertFalse(screenOn(offered.copy(phase = DictationPhase.Turning)))
        assertTrue(screenOn(recording))
        assertFalse(screenOn(offered))
        assertTrue(screenOn(recording))
        assertFalse(screenOn(offered.copy(problem = Problem.Recording("The microphone stopped (-3)."))))
        // The power key, a call: the recording ends and is sent, not dropped.
        assertTrue(screenOn(recording))
        compose.runOnIdle { owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_PAUSE) }
        compose.waitForIdle()
        assertEquals(listOf("Leave"), asked)
        // Leaving when nothing records asks for nothing.
        compose.runOnIdle { owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME) }
        screenOn(offered)
        compose.runOnIdle { owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_PAUSE) }
        compose.waitForIdle()
        assertEquals(listOf("Leave"), asked)
    }

    private companion object {
        const val DICTATE = "Dictate: hold, or tap to lock"
        const val SLIDE_STEPS = 8
    }
}
