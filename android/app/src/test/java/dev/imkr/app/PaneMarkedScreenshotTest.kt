package dev.imkr.app

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.unit.sp
import com.github.takahirom.roborazzi.captureRoboImage
import dev.imkr.app.pane.PaneActions
import dev.imkr.app.pane.PaneHeading
import dev.imkr.app.pane.PaneMargin
import dev.imkr.app.pane.PaneScreen
import dev.imkr.app.pane.PaneUiState
import dev.imkr.app.ui.ImkrTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PaneFit

/**
 * Marked text near the right edge of a pane at the phone's size (pane_marked.png): the text keeps its
 * margins, the end's handle is drawn inside the screen. A 412 dp wide phone, as in [ScreenshotTest].
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = PHONE)
class PaneMarkedScreenshotTest {
    @get:Rule val compose = createComposeRule()

    @Test
    fun `a long press marks a word near the right edge, its handle inside the screen`() {
        compose.setContent {
            var text by remember { mutableStateOf<String?>(null) }
            val actions =
                object : PaneActions by paneActions {
                    override fun fit(fit: PaneFit) {
                        text = claudeAt(fit)
                    }
                }
            ImkrTheme {
                val state = PaneUiState(text = text.orEmpty())
                PaneScreen(PaneHeading("claude in android-handygroesse"), state, TextFieldState(), actions)
            }
        }
        compose.waitForIdle()
        compose.onNode(hasText("Welcome to Claude Code", substring = true)).performTouchInput {
            // "  while the phone shows it, and gets the computer's": the "s" of "computer's", column 50 of line 8.
            val cell = (12 * 0.6).sp.toPx()
            longClick(Offset(PaneMargin.toPx() + cell * 50.5f, (12 * 1.2).sp.toPx() * 8.5f))
        }
        compose.waitForIdle()
        compose.onRoot().captureRoboImage("src/test/screenshots/pane_marked.png")
    }
}
