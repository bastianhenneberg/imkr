package dev.imkr.app

import android.os.SystemClock
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import dev.imkr.app.answers.AnswersActions
import dev.imkr.app.answers.AnswersScreen
import dev.imkr.app.answers.AnswersUiState
import dev.imkr.app.answers.RELEASE
import dev.imkr.app.answers.SHORT
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Problem
import dev.imkr.app.sessions.SessionsBar
import dev.imkr.app.sessions.SessionsScreen
import dev.imkr.app.sessions.SessionsUiState
import dev.imkr.app.sessions.withLaunches
import dev.imkr.app.start.Launch
import dev.imkr.app.start.LaunchScreen
import dev.imkr.app.ui.ImkrTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.SessionStarts
import uniffi.imkr_mobile.StartedSession
import java.util.TimeZone

/** What a keeper's answers and a starting session look like, as [ScreenshotTest]. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = PHONE)
class AnswersScreenshotTest {
    @get:Rule val compose = createComposeRule()

    private fun capture(
        name: String,
        content: @Composable () -> Unit,
    ) {
        compose.setContent { ImkrTheme(content) }
        compose.onRoot().captureRoboImage("src/test/screenshots/$name.png")
    }

    @Test
    fun `while a session starts, which one, where and for how long`() =
        capture("start_loading") {
            val asked = NewSession("laptop", "~/Development/site", null, SessionStarts.AGENT, null)
            LaunchScreen(Launch(1, asked, "laptop", SystemClock.elapsedRealtime()), onLeave = {})
        }

    @Test
    fun `sessions started in the background, over the list`() =
        capture("sessions_launches") {
            val asked = NewSession("laptop", "~/Development/site", null, SessionStarts.AGENT, null)
            val launch = Launch(1, asked, "laptop", SystemClock.elapsedRealtime(), left = true)
            val ready = Answer.Ok(StartedSession("laptop", "api", 0u, asking = false, sent = true))
            val refused = Answer.Err(Problem.Server(409, "there is a session shop already"))
            val launches =
                listOf(
                    launch,
                    launch.copy(id = 2, outcome = ready),
                    launch.copy(id = 3, asked = asked.copy(name = "shop"), outcome = refused),
                )
            val state = SessionsUiState.Shown(STATE).withLaunches(launches)
            SessionsScreen(SessionsBar("codingmachine", "Pixel 9"), state, noSessionsActions)
        }

    /** The keeper's answers, [opened] whole or the list. Times in UTC. */
    private fun answers(
        name: String,
        opened: UInt?,
        draft: String = "",
    ) {
        val zone = TimeZone.getDefault()
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"))
        try {
            capture(name) {
                val state = AnswersUiState(listOf(RELEASE, SHORT), opened = opened)
                AnswersScreen("hive-mind", state, TextFieldState(draft), answersActions)
            }
        } finally {
            TimeZone.setDefault(zone)
        }
    }

    @Test
    fun `a keeper's answers, the newest first`() = answers("answers_list", opened = null)

    @Test
    fun `an answer whole, a reply typed`() = answers("answers_whole", 12u, "Then release it.")

    private val answersActions =
        object : AnswersActions {
            override fun refresh() = Unit

            override fun open(id: UInt) = Unit

            override fun close() = Unit

            override fun reply() = Unit

            override fun back() = Unit
        }
}
