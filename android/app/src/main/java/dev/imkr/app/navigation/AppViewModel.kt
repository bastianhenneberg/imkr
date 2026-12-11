package dev.imkr.app.navigation

import androidx.compose.runtime.getValue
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

    /** The machine this device is paired with, once known. */
    var paired: Paired? by mutableStateOf(null)
        private set

    /** A link opened while the stored pairing was still being read. */
    private var openedEarly: String? = null

    /** A notification tapped while the stored pairing was still being read. */
    private var paneEarly: Route.Pane? = null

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
                }
            }
            openedEarly?.let(::openLink)
            paneEarly?.let(::openPane)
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
     * A tapped notification's pane: over the sessions, so back leads there.
     * Without a pairing there is nothing to open.
     */
    fun openPane(pane: Route.Pane) {
        if (backStack.lastOrNull() == Route.Starting) {
            paneEarly = pane
            return
        }
        paneEarly = null
        if (paired == null) return
        showOnly(Route.Sessions)
        backStack.add(pane)
    }

    /** A pairing link the app was opened with: always asks to confirm. */
    fun openLink(link: String) {
        if (backStack.lastOrNull() == Route.Starting) {
            openedEarly = link
            return
        }
        openedEarly = null
        if (backStack.lastOrNull() is Route.Pair) backStack.removeAt(backStack.lastIndex)
        backStack.add(Route.Pair(link = link))
    }

    fun onPaired(now: Paired) {
        paired = now
        showOnly(Route.Sessions)
    }

    /** Drops the pairing, its key included, and asks to pair again. */
    fun forget(reason: PairAgain?) {
        paired?.let(onForget)
        paired = null
        showOnly(Route.Pair(reason = reason))
        viewModelScope.launch { withContext(io) { store.clear() } }
    }

    fun open(pane: Route.Pane) {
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
    }
}
