package dev.imkr.app

import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
import com.github.takahirom.roborazzi.captureRoboImage
import dev.imkr.app.pairing.LinkProblem
import dev.imkr.app.pairing.PairActions
import dev.imkr.app.pairing.PairScreen
import dev.imkr.app.pairing.PairUiState
import dev.imkr.app.ui.ImkrTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PairLink

/**
 * The pairing screen, compared with the PNGs in src/test/screenshots as
 * [ScreenshotTest] does: the link to paste, a link that is none, and the
 * machine to confirm. The iPhone app draws the same states (apple/Tests/SnapshotTests.swift).
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = PAIR_PHONE)
class PairScreenshotTest {
    @get:Rule val compose = createComposeRule()

    private val actions =
        object : PairActions {
            override fun onLinkChange(text: String) = Unit

            override fun onReadLink() = Unit

            override fun onEditLink() = Unit

            override fun onDeviceNameChange(name: String) = Unit

            override fun onConfirm() = Unit

            override fun onDetails() = Unit
        }

    private fun show(
        name: String,
        state: PairUiState,
    ) {
        compose.setContent { ImkrTheme { PairScreen(state, null, actions) } }
        compose.onRoot().captureRoboImage("src/test/screenshots/$name.png")
    }

    @Test
    fun `pairing, the link to paste`() = show("pair_link", PairUiState())

    @Test
    fun `pairing, a link that is none`() =
        show("pair_not_a_link", PairUiState(linkText = "https://example.com/", linkProblem = LinkProblem.NotAPairLink))

    @Test
    fun `pairing, the machine to confirm`() =
        show(
            "pair_confirm",
            PairUiState(link = PairLink("127.0.0.1", 4658u, "ABCD-EFGH", "ab".repeat(32)), deviceName = "Pixel 9"),
        )
}

private const val PAIR_PHONE = "w412dp-h915dp-xxhdpi"
