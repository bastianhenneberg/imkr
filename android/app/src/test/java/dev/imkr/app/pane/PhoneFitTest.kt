package dev.imkr.app.pane

import androidx.compose.ui.geometry.Size
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.imkr_mobile.PaneFit

class PhoneFitTest {
    /** 12 sp monospace on a 3.5x screen, as measured: 25.2 px wide, 50.4 px high. */
    private val cell = Size(25.2f, 50.4f)

    @Test
    fun `whole characters that fit, upright and turned`() {
        // A 1440 px wide phone, its text area 2600 px high.
        assertEquals(PaneFit(57u, 51u), phoneFit(Size(1440f, 2600f), cell))
        // Turned: wide and low.
        assertEquals(PaneFit(103u, 21u), phoneFit(Size(2600f, 1100f), cell))
    }

    @Test
    fun `the keyboard takes rows, not columns`() {
        assertEquals(PaneFit(57u, 28u), phoneFit(Size(1440f, 1450f), cell))
    }

    @Test
    fun `never below what the machine accepts, nothing measured gives the least`() {
        assertEquals(PaneFit(20u, 5u), phoneFit(Size(100f, 60f), cell))
        assertEquals(PaneFit(20u, 5u), phoneFit(Size(1440f, 2600f), Size.Zero))
    }
}
