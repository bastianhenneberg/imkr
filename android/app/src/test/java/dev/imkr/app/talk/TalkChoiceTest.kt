package dev.imkr.app.talk

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import dev.imkr.app.pane.PaneAddress
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class TalkChoiceTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val at = PaneAddress("laptop", "work", 3u)

    private fun started() = PreferencesTalkChoice(context)

    @Test
    fun `each pane keeps its view across restarts, and the pairing takes them with it`() {
        assertFalse("the terminal is what a pane begins with", started().of(at))
        started().choose(at, true)
        assertTrue(started().of(at))
        assertFalse(started().of(at.copy(pane = 4u)))
        assertFalse(started().of(at.copy(host = null)))
        started().choose(at, false)
        assertFalse(started().of(at))
        started().choose(at, true)
        started().clear()
        assertFalse(started().of(at))
    }
}
