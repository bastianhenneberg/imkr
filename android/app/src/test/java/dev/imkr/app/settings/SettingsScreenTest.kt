package dev.imkr.app.settings

import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SettingsScreenTest {
    @get:Rule val compose = createComposeRule()

    private val asked = mutableListOf<String>()

    private val actions =
        object : SettingsActions {
            override fun back() {
                asked += "back"
            }

            override fun notices() {
                asked += "notices"
            }

            override fun answers(on: Boolean) {
                asked += "answers $on"
            }

            override fun unpair() {
                asked += "unpair"
            }
        }

    private fun show(
        device: String = "Pixel 8",
        notifying: Boolean = false,
        answers: Boolean = true,
    ) {
        val facts = SettingsFacts("codingmachine", device, notifying, answers, "0.21.165")
        compose.setContent { SettingsScreen(facts, actions) }
    }

    @Test
    fun `notifications are a row that says whether they are on and opens them`() {
        show(notifying = true)
        val row = compose.onNode(hasText("Notifications") and hasText("On") and hasClickAction())
        row.assertHeightIsAtLeast(48.dp)
        row.performClick()
        assertEquals(listOf("notices"), asked)
    }

    @Test
    fun `off, the row says so`() {
        show(notifying = false)
        compose.onNode(hasText("Notifications") and hasText("Off") and hasClickAction()).assertExists()
    }

    @Test
    fun `the answers button is a switch that says whether it is on, a tap turns it`() {
        show(answers = false)
        val row = compose.onNode(hasText("Answers button") and hasClickAction())
        row.assertIsOff().assertHeightIsAtLeast(48.dp).performClick()
        assertEquals(listOf("answers true"), asked)
    }

    @Test
    fun `unpairing sits below notifications, asks first and says what the machine keeps`() {
        show()
        val notices = compose.onNodeWithText("Notifications").fetchSemanticsNode().boundsInRoot
        val unpair = compose.onNodeWithText("Unpair from codingmachine").fetchSemanticsNode().boundsInRoot
        assertTrue("$notices $unpair", unpair.top > notices.bottom)
        compose.onNodeWithText("Unpair from codingmachine").performClick()
        compose.onNodeWithText("Unpair from codingmachine?").assertExists()
        compose
            .onNodeWithText(
                "This phone forgets the pairing and its key. The machine keeps listing this device as " +
                    "“Pixel 8” until you run there: imkr remote forget 'Pixel 8'",
            ).assertExists()
        compose.onNodeWithText("Cancel").performClick()
        compose.onNodeWithText("Unpair from codingmachine?").assertDoesNotExist()
        assertEquals(emptyList<String>(), asked)
        compose.onNodeWithText("Unpair from codingmachine").performClick()
        compose.onNodeWithText("Unpair").performClick()
        assertEquals(listOf("unpair"), asked)
    }

    @Test
    fun `only a divider lies between notifications, the answers button, the symbols and unpairing, no empty space`() {
        show()

        fun row(text: String) = compose.onNode(hasText(text) and hasClickAction()).getUnclippedBoundsInRoot()
        val notices = row("Notifications")
        val answers = row("Answers button")
        val symbols = row("Symbols")
        val unpair = row("Unpair from codingmachine")
        assertTrue("${notices.bottom} ${answers.top}", answers.top - notices.bottom in 0.dp..1.dp)
        assertTrue("${answers.bottom} ${symbols.top}", symbols.top - answers.bottom in 0.dp..1.dp)
        assertTrue("${symbols.bottom} ${unpair.top}", unpair.top - symbols.bottom in 0.dp..1.dp)
    }

    @Test
    fun `symbols opens the legend, close shuts it`() {
        show()
        compose.onNode(hasText("Symbols") and hasClickAction()).performClick()
        // Each entry is said as its meaning.
        compose.onNodeWithContentDescription("Waits for you: a question or a permission").assertExists()
        compose.onNodeWithText("Close").performClick()
        compose.onNodeWithContentDescription("Waits for you: a question or a permission").assertDoesNotExist()
        assertEquals(emptyList<String>(), asked)
    }

    @Test
    fun `the name to forget is the one the machine uses now`() {
        show(device = "handy")
        compose.onNodeWithText("Unpair from codingmachine").performClick()
        compose.onNodeWithText("“handy” until you run there: imkr remote forget handy", substring = true).assertExists()
    }

    @Test
    fun `the version and the pairing are shown, back goes back`() {
        show()
        compose.onNodeWithText("imkr app 0.21.165").assertExists()
        compose.onNodeWithText("Paired with codingmachine as “Pixel 8”").assertExists()
        compose.onNodeWithContentDescription("Back").assertHasClickAction().performClick()
        assertEquals(listOf("back"), asked)
    }
}
