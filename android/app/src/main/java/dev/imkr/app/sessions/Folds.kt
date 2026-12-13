package dev.imkr.app.sessions

import android.content.Context
import androidx.core.content.edit
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Session

/** Which groups of the session list are open, and what it is filtered by, kept across restarts. */
interface FoldStore {
    /** What was stored, by [Folds] key. */
    fun load(): Map<String, Boolean>

    fun save(
        key: String,
        open: Boolean,
    )

    fun loadFilter(): ListFilter

    fun saveFilter(filter: ListFilter)
}

/**
 * What the session list shows: only the sessions that wait for the person
 * ([needsMe]), and only one [machine]'s (by name; `null`, all). Kept like the
 * folds: it is how the person reads the list, and the chips over it say so.
 */
data class ListFilter(
    val needsMe: Boolean = false,
    val machine: String? = null,
)

/** In the app's own preferences: nothing secret, nothing a backup must leave out. */
class PreferencesFoldStore(
    context: Context,
) : FoldStore {
    private val preferences = context.getSharedPreferences("folds", Context.MODE_PRIVATE)

    /** The filter apart from the folds, which are every key of their own file. */
    private val filter = context.getSharedPreferences("sessions", Context.MODE_PRIVATE)

    override fun load(): Map<String, Boolean> =
        preferences.all.mapNotNull { (key, value) -> (value as? Boolean)?.let { key to it } }.toMap()

    override fun save(
        key: String,
        open: Boolean,
    ) = preferences.edit { putBoolean(key, open) }

    override fun loadFilter(): ListFilter {
        val needsMe = filter.getBoolean(NEEDS_ME, false)
        return ListFilter(needsMe, filter.getString(MACHINE, null))
    }

    override fun saveFilter(filter: ListFilter) =
        this.filter.edit {
            putBoolean(NEEDS_ME, filter.needsMe)
            putString(MACHINE, filter.machine)
        }

    private companion object {
        const val NEEDS_ME = "needs_me"
        const val MACHINE = "machine"
    }
}

/** The groups that open and shut, and how each starts. */
object Folds {
    /**
     * A machine's group, by its name. One that is off starts shut, under a key
     * of its own: opened while it was off, it does not stay open for good.
     */
    fun machine(machine: Machine): Pair<String, Boolean> =
        if (machine.problem == null) "machine:${machine.name}" to true else "off:${machine.name}" to false

    /**
     * A session's panes and the sessions it started: open until shut. By its
     * machine and name, so it stays shut while the session runs on.
     */
    fun session(session: Session): Pair<String, Boolean> = "session:${session.host.orEmpty()}:${session.name}" to true

    /** A machine's stopped and closed sessions: shut until opened. */
    fun closed(machine: Machine): Pair<String, Boolean> = "closed:${machine.name}" to false
}
