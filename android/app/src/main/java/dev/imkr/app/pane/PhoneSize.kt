package dev.imkr.app.pane

import android.content.Context
import androidx.compose.ui.geometry.Size
import androidx.core.content.edit
import uniffi.imkr_mobile.PaneFit
import kotlin.math.floor

/**
 * Whether a pane opened here takes the phone's size ("Phone size"), kept
 * across restarts: on, the pane gets as many columns and rows as fit the
 * screen at a readable size and its programs draw for that; off, it keeps
 * the computer's size and is shown at the same readable size, wider than
 * the screen: moved sideways.
 */
interface PhoneSizeStore {
    fun load(): Boolean

    fun save(on: Boolean)
}

/** In the app's own preferences: nothing secret, nothing a backup must leave out. */
class PreferencesPhoneSizeStore(
    context: Context,
) : PhoneSizeStore {
    private val preferences = context.getSharedPreferences("pane", Context.MODE_PRIVATE)

    override fun load(): Boolean = preferences.getBoolean(KEY, true)

    override fun save(on: Boolean) = preferences.edit { putBoolean(KEY, on) }

    private companion object {
        const val KEY = "phone_size"
    }
}

/**
 * The columns and rows of [cell]-sized characters that fit [area], both in
 * pixels: the size a pane takes on this phone. Never below what the machine
 * accepts (20 columns, 5 rows): it would widen it anyway.
 */
fun phoneFit(
    area: Size,
    cell: Size,
): PaneFit {
    val cols = if (cell.width > 0f) floor(area.width / cell.width).toInt() else 0
    val rows = if (cell.height > 0f) floor(area.height / cell.height).toInt() else 0
    return PaneFit(cols.coerceIn(MIN_COLS, MAX).toUShort(), rows.coerceIn(MIN_ROWS, MAX).toUShort())
}

private const val MIN_COLS = 20
private const val MIN_ROWS = 5
private const val MAX = 500
