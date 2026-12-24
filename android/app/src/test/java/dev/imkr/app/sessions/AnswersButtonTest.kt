package dev.imkr.app.sessions

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class AnswersButtonTest {
    @Test
    fun `shown until turned off, and off stays off after a restart`() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val button = PreferencesAnswersButton(context)
        assertTrue(button.shown.value)
        button.show(false)
        assertFalse(button.shown.value)
        assertFalse(PreferencesAnswersButton(context).shown.value)
    }
}
