package dev.imkr.app.navigation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.imkr.app.core.Answer
import dev.imkr.app.core.Core
import dev.imkr.app.core.asking
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import dev.imkr.app.pane.PaneAddress
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.imkr_mobile.Paired

/**
 * A screen of the app. Keys hold no secret: Navigation 3 keys saved state by
 * their text, and the token stays in [AppViewModel.paired].
 */
sealed interface Route {
    /** While the stored pairing is read. */
    data object Starting : Route

    /** Pairing. [link] is a link the app was opened with; [reason] why pairing is asked again. */
    data class Pair(
        val link: String? = null,
        val reason: PairAgain? = null,
    ) : Route

    data object Sessions : Route

    /** One pane, under the title [label]. */
    data class Pane(
        val at: PaneAddress,
        val label: String,
    ) : Route

    /** The question board of [session] (on [host] behind the machine), with question F[open] open. */
    data class Questions(
        val host: String?,
        val session: String,
        val open: UInt? = null,
    ) : Route

    /** What the keeper of [session] (on [host] behind the machine) answered the person. */
    data class Answers(
        val host: String?,
        val session: String,
    ) : Route

    /** The form for a new session. */
    data object NewSession : Route

    /** The app's settings; the machine lists this phone as [device]. */
    data class Settings(
        val device: String,
    ) : Route
}

/** Why the app asks to pair again. */
enum class PairAgain {
    /** The stored pairing could not be read any more. */
    Lost,

    /** The machine does not know this device any more. */
    Revoked,
}

/**
 * Which screens are open, and the pairing they work with. Lives as long as
 * the activity, rotations included; after the process ends it starts again
 * from the stored pairing.
 */
class AppViewModel(
    private val store: PairingStore,
    private val core: Core,
    private val io: CoroutineDispatcher,
    private val onForget: (Paired) -> Unit = {},
) : ViewModel() {
    val backStack = mutableStateListOf<Route>(Route.Starting)

    private var pairedNow: Paired? by mutableStateOf(null)

    /** The machine this device is paired with, once known. */
    var paired: Paired?
        get() = pairedNow
        private set(pairing) {
            if (pairing != pairedNow) pairings++
            pairedNow = pairing
        }

    /**
     * Counts the pairings worked with since the app started: a new pairing,
     * by link or by a move to TLS, counts one up. The screens are kept per
     * pairing, so a new one connects them anew and the old connections close
     * with the screens built on them.
     */
    var pairings: Int by mutableIntStateOf(0)
        private set

    /**
     * Whether a pane screen shows its window's layout of panes: folded away
     * to begin with, and as left from one pane to the next while the app runs.
     */
    var paneLayout: Boolean by mutableStateOf(false)

    /** A link opened while the stored pairing was still being read. */
    private var openedEarly: String? = null

    /** A notification tapped while the stored pairing was still being read. */
    private var tappedEarly: Route? = null

    /** Reading on behind the "pair again" screen. */
    private var readingOn: Job? = null

    init {
        viewModelScope.launch {
            when (val stored = readStored()) {
                is Stored.Found -> {
                    paired = stored.paired
                    showOnly(Route.Sessions)
                    if (stored.paired.fingerprint == null) moveToTls(stored.paired)
                }

                Stored.Nothing -> {
                    showOnly(Route.Pair())
                }

                Stored.Lost -> {
                    showOnly(Route.Pair(reason = PairAgain.Lost))
                    readingOn = launch { readOn() }
                }
            }
            openedEarly?.let(::openLink)
            tappedEarly?.let(::openTapped)
        }
    }

    /**
     * The stored pairing, read again a few times while it cannot be read: right
     * after an update the Keystore may not answer yet, and the live service reads
     * it at the same moment. What cannot be read is never deleted here: a pairing
     * goes only when the machine refuses it or the person unpairs.
     */
    private suspend fun readStored(): Stored {
        var stored = withContext(io) { store.load() }
        repeat(READS - 1) {
            if (stored != Stored.Lost) return stored
            delay(READ_AGAIN_MS)
            stored = withContext(io) { store.load() }
        }
        return stored
    }

    /**
     * The stored pairing, read on behind the "pair again" screen while it cannot
     * be read, waits growing from [READ_ON_FIRST_MS] to [READ_ON_LONGEST_MS] for
     * [READ_ON_FOR_MS]: a Keystore that does not answer for longer than the
     * first reads, right after an update, still gives the pairing back, and the
     * app moves on to the sessions. Ends when the person pairs or opens a link.
     */
    private suspend fun readOn() {
        var wait = READ_ON_FIRST_MS
        var waited = 0L
        while (waited < READ_ON_FOR_MS) {
            delay(wait)
            waited += wait
            wait = (wait * 2).coerceAtMost(READ_ON_LONGEST_MS)
            when (val stored = withContext(io) { store.load() }) {
                is Stored.Found -> {
                    if (backStack.lastOrNull() == Route.Pair(reason = PairAgain.Lost)) {
                        paired = stored.paired
                        showOnly(Route.Sessions)
                    }
                    return
                }

                Stored.Nothing -> {
                    return
                }

                Stored.Lost -> {}
            }
        }
    }

    /**
     * A pairing from before TLS: the core asks the machine for its TLS port and
     * certificate, over the VPN this pairing already trusts, and proves both work.
     * Kept from then on; if it fails, the pairing stays as it was and the next
     * start tries again.
     */
    private fun moveToTls(before: Paired) {
        viewModelScope.launch {
            val moved =
                withContext(io) {
                    (asking { core.upgradeToTls(before) } as? Answer.Ok)?.value?.also(store::save)
                }
            if (moved != null && paired == before) paired = moved
        }
    }

    /**
     * A tapped notification's pane or question: over the sessions, so back
     * leads there. Without a pairing there is nothing to open.
     */
    fun openTapped(route: Route) {
        if (backStack.lastOrNull() == Route.Starting) {
            tappedEarly = route
            return
        }
        tappedEarly = null
        if (paired == null) return
        showOnly(Route.Sessions)
        backStack.add(route)
    }

    /** A pairing link the app was opened with: always asks to confirm. */
    fun openLink(link: String) {
        if (backStack.lastOrNull() == Route.Starting) {
            openedEarly = link
            return
        }
        openedEarly = null
        readingOn?.cancel()
        if (backStack.lastOrNull() is Route.Pair) backStack.removeAt(backStack.lastIndex)
        backStack.add(Route.Pair(link = link))
    }

    fun onPaired(now: Paired) {
        readingOn?.cancel()
        paired = now
        showOnly(Route.Sessions)
    }

    /** Drops the pairing, its key included, and asks to pair again. */
    fun forget(reason: PairAgain?) {
        readingOn?.cancel()
        paired?.let(onForget)
        paired = null
        showOnly(Route.Pair(reason = reason))
        viewModelScope.launch { withContext(io) { store.clear() } }
    }

    fun open(route: Route) {
        backStack.add(route)
    }

    /**
     * Another pane in place of the one on screen, or of the form that started
     * its session: back still leads to the sessions.
     */
    fun switchTo(pane: Route.Pane) {
        val top = backStack.lastOrNull()
        if (top is Route.Pane || top == Route.NewSession) backStack.removeAt(backStack.lastIndex)
        backStack.add(pane)
    }

    /** Back. With one screen left, Navigation 3 lets the system close the app instead. */
    fun back() {
        if (backStack.size > 1) backStack.removeAt(backStack.lastIndex)
    }

    private fun showOnly(route: Route) {
        backStack.clear()
        backStack.add(route)
    }

    private companion object {
        /** How often an unreadable pairing is read before pairing is asked again. */
        const val READS = 4

        /** The wait between two reads. */
        const val READ_AGAIN_MS = 500L

        /** The first wait when reading on, doubled each time up to [READ_ON_LONGEST_MS]. */
        const val READ_ON_FIRST_MS = 2_000L

        const val READ_ON_LONGEST_MS = 300_000L

        /** How long it reads on: an unreadable pairing that stays so is a matter for pairing again. */
        const val READ_ON_FOR_MS = 3_600_000L
    }
}
