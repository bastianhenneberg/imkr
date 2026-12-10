package dev.imkr.app.pairing

import android.os.Build
import android.provider.Settings
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment

@RunWith(RobolectricTestRunner::class)
class PhoneNameTest {
    private val context = RuntimeEnvironment.getApplication()

    @Test
    fun `the name the owner gave the phone comes first`() {
        Settings.Global.putString(context.contentResolver, Settings.Global.DEVICE_NAME, " Bastians Pixel ")
        assertEquals("Bastians Pixel", phoneName(context))
    }

    @Test
    fun `without one, the model`() {
        Settings.Global.putString(context.contentResolver, Settings.Global.DEVICE_NAME, "")
        assertEquals(Build.MODEL, phoneName(context))
    }
}
