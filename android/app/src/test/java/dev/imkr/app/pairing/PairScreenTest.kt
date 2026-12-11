package dev.imkr.app.pairing

import android.view.View
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import dev.imkr.app.LINK
import dev.imkr.app.core.Problem
import dev.imkr.app.core.toProblem
import dev.imkr.app.navigation.PairAgain
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.ClientException

@RunWith(RobolectricTestRunner::class)
class PairScreenTest {
    @get:Rule val compose = createComposeRule()

    /** Records what the screen asks for and keeps the state it is shown. */
    private class Recorder : PairActions {
        var state by mutableStateOf(PairUiState(deviceName = "Pixel 9"))
        val asked = mutableListOf<String>()

        override fun onLinkChange(text: String) {
            state = state.copy(linkText = text)
        }

        override fun onReadLink() {
            asked += "read"
        }

        override fun onEditLink() {
            asked += "edit"
        }

        override fun onDeviceNameChange(name: String) {
            state = state.copy(deviceName = name)
        }

        override fun onConfirm() {
            asked += "confirm"
        }

        override fun onDetails() {
            asked += "details"
        }
    }

    private val recorder = Recorder()

    private fun show(reason: PairAgain? = null) = compose.setContent { PairScreen(recorder.state, reason, recorder) }

    @Test
    fun `a link is pasted and read`() {
        show()
        compose.onNodeWithText("Continue").assertIsNotEnabled()
        compose.onNodeWithText("Pairing link").performTextInput("http://x:1/pair?code=a")
        compose.onNodeWithText("Continue").assertIsEnabled().performClick()
        assertEquals(listOf("read"), recorder.asked)
    }

    @Test
    fun `a wrong link is said under the field`() {
        recorder.state = recorder.state.copy(linkText = "nonsense", linkProblem = LinkProblem.NotAPairLink)
        show()
        compose.onNodeWithText("This is not an imkr pairing link.").assertExists()
    }

    @Test
    fun `a damaged certificate part is said under the field`() {
        recorder.state =
            recorder.state.copy(linkText = "http://x:1/pair?code=a&fp=0", linkProblem = LinkProblem.BadCertificate)
        show()
        compose
            .onNodeWithText("The certificate part of this pairing link is damaged: scan or copy it again.")
            .assertExists()
    }

    @Test
    fun `the machine is confirmed with the device name`() {
        recorder.state = recorder.state.copy(link = LINK)
        show()
        compose.onNodeWithText("Pair with the machine at 100.64.1.2, port 7681?").assertExists()
        compose.onNodeWithText("Pixel 9").assertExists()
        compose.onNodeWithText("Pair").performClick()
        compose.onNodeWithText("Other link").performClick()
        assertEquals(listOf("confirm", "edit"), recorder.asked)
    }

    @Test
    fun `autofill is off while the name is asked, and back after`() {
        var view: View? = null
        recorder.state = recorder.state.copy(link = LINK)
        compose.setContent {
            view = LocalView.current
            PairScreen(recorder.state, null, recorder)
        }
        // What Android asks before it autofills the field: false, for the root says no for all under it.
        assertEquals(false, view?.isImportantForAutofill)
        recorder.state = recorder.state.copy(link = null)
        compose.waitForIdle()
        assertEquals(true, view?.isImportantForAutofill)
    }

    @Test
    fun `the name field is no username to autofill`() {
        recorder.state = recorder.state.copy(link = LINK)
        show()
        val hinted = SemanticsMatcher.expectValue(SemanticsProperties.ContentType, DEVICE_NAME)
        compose.onNode(hasSetTextAction()).assert(hinted)
    }

    @Test
    fun `no pairing without a device name`() {
        recorder.state = recorder.state.copy(link = LINK, deviceName = " ")
        show()
        compose.onNodeWithText("Pair").assertIsNotEnabled()
    }

    @Test
    fun `a name like the machine's is refused in the machine's words`() {
        val said = "That is the name of this machine, not of the device: name the device after itself."
        recorder.state = recorder.state.copy(link = LINK, problem = ClientException.NameRefused(said).toProblem())
        show()
        compose.onNodeWithText(said).assertExists()
        compose.onNodeWithText("The machine said", substring = true).assertDoesNotExist()
    }

    @Test
    fun `a refused pairing says why`() {
        recorder.state = recorder.state.copy(link = LINK, problem = Problem.WrongCode("expired"))
        show()
        compose
            .onNodeWithText("The code was not accepted: expired. Run imkr remote pair again for a new one.")
            .assertExists()
    }

    @Test
    fun `a lost pairing asks to pair again`() {
        show(PairAgain.Lost)
        compose.onNodeWithText("cannot be read right now", substring = true).assertExists()
    }

    @Test
    fun `a lost pairing offers its details, and shows them once asked`() {
        show(PairAgain.Lost)
        compose.onNodeWithText("Details").performClick()
        assertEquals(listOf("details"), recorder.asked)
        recorder.state = recorder.state.copy(details = "unreadable by main: javax.crypto.AEADBadTagException: null")
        compose.onNodeWithText("AEADBadTagException", substring = true).assertExists()
        compose.onNodeWithText("Copy").assertExists()
    }

    @Test
    fun `a revoked pairing offers no details`() {
        show(PairAgain.Revoked)
        compose.onNodeWithText("Details").assertDoesNotExist()
    }

    @Test
    fun `a revoked pairing says the machine forgot the device`() {
        show(PairAgain.Revoked)
        compose.onNodeWithText("does not know this device any more", substring = true).assertExists()
    }
}
