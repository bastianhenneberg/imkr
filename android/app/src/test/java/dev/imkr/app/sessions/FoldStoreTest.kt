package dev.imkr.app.sessions

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

/** The list's folds and filter in the app's preferences, read back as a restarted app reads them. */
@RunWith(RobolectricTestRunner::class)
class FoldStoreTest {
    private val context: Context = ApplicationProvider.getApplicationContext()

    @Test
    fun `the filter starts off and all machines, and is read back as saved`() {
        assertEquals(ListFilter(), PreferencesFoldStore(context).loadFilter())
        PreferencesFoldStore(context).saveFilter(ListFilter(needsMe = true, machine = "laptop"))
        assertEquals(ListFilter(needsMe = true, machine = "laptop"), PreferencesFoldStore(context).loadFilter())
        PreferencesFoldStore(context).saveFilter(ListFilter(needsMe = false, machine = null))
        assertEquals(ListFilter(), PreferencesFoldStore(context).loadFilter())
    }

    @Test
    fun `the filter is not taken for a fold`() {
        val store = PreferencesFoldStore(context)
        store.save("machine:laptop", false)
        store.saveFilter(ListFilter(needsMe = true, machine = "laptop"))
        assertEquals(mapOf("machine:laptop" to false), PreferencesFoldStore(context).load())
    }
}
