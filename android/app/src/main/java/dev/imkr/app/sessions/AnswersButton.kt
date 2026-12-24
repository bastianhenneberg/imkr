package dev.imkr.app.sessions

import android.content.Context
import androidx.core.content.edit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * Whether the session list shows the button for a keeper's answers behind
 * its name, kept across restarts. Without it the answers are still in the
 * menu of the keeper's panes.
 */
interface AnswersButton {
    val shown: StateFlow<Boolean>

    fun show(on: Boolean)
}

/** In the app's own preferences: nothing secret. */
class PreferencesAnswersButton(
    context: Context,
) : AnswersButton {
    private val preferences = context.getSharedPreferences("list", Context.MODE_PRIVATE)
    private val state = MutableStateFlow(preferences.getBoolean(KEY, true))

    override val shown: StateFlow<Boolean> = state

    override fun show(on: Boolean) {
        state.value = on
        preferences.edit { putBoolean(KEY, on) }
    }

    private companion object {
        const val KEY = "answers_button"
    }
}
