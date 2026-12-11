package dev.imkr.app.notify

import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import dev.imkr.app.R
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.imkr_mobile.NoticeKind

@RunWith(RobolectricTestRunner::class)
class NoticesDialogTest {
    @get:Rule val compose = createComposeRule()

    private val asked = mutableListOf<Any>()

    private val actions =
        object : NoticeActions {
            override fun turn(on: Boolean) {
                asked += on
            }

            override fun switch(
                kind: NoticeKind,
                on: Boolean,
            ) {
                asked += kind to on
            }

            override fun allowBackground() {
                asked += "background"
            }

            override fun close() {
                asked += "close"
            }
        }

    private fun show(setup: NoticeSetup) {
        compose.setContent { NoticesDialog(setup, actions) }
    }

    @Test
    fun `off, only the main switch can be used`() {
        show(NoticeSetup(NoticeChoice(on = false), distributor = true))
        compose.onNodeWithText("Notify me").assertIsOff()
        compose.onNodeWithText("An agent waits for you").assertIsNotEnabled()
        compose.onNodeWithText("Notify me").performClick()
        assertEquals(listOf<Any>(true), asked)
    }

    @Test
    fun `on, each kind switches, done starts off`() {
        show(NoticeSetup(NoticeChoice(on = true), distributor = true))
        compose.onNodeWithText("An agent waits for you").assertIsOn()
        compose.onNodeWithText("An agent is done").assertIsOff()
        compose.onNodeWithText("An agent is done").performClick()
        compose.onNodeWithText("An agent failed").performClick()
        compose.onNodeWithText("Notify me").performClick()
        compose.onNodeWithText("Done").performClick()
        assertEquals(listOf(NoticeKind.DONE to true, NoticeKind.FAILED to false, false, "close"), asked)
        compose.onNodeWithText("connection to the machine in the background", substring = true).assertExists()
    }

    @Test
    fun `on with battery limits, it leads to the setting and says what the maker wants`() {
        show(NoticeSetup(NoticeChoice(on = true), false, unrestricted = false, makerHint = R.string.hint_xiaomi))
        compose.onNodeWithText("Allow in the background").performScrollTo().performClick()
        assertEquals(listOf<Any>("background"), asked)
        compose.onNodeWithText("Autostart", substring = true).assertExists()
    }

    @Test
    fun `off, or allowed already, nothing about the battery`() {
        show(NoticeSetup(NoticeChoice(on = false), false, unrestricted = false, makerHint = R.string.hint_samsung))
        compose.onNodeWithText("Allow in the background").assertDoesNotExist()
        compose.onNodeWithText("Never sleeping apps", substring = true).assertDoesNotExist()
    }
}
