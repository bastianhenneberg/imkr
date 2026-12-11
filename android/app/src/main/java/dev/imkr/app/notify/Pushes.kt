package dev.imkr.app.notify

import dev.imkr.app.core.Core
import dev.imkr.app.core.asking
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.NoticeException
import uniffi.imkr_mobile.Paired
import uniffi.imkr_mobile.State

/**
 * What arrives from the push distributor ([PushReceiver]), and telling the
 * paired machine where this phone takes its notifications. Calls to the
 * machine run on [io] in [scope], which outlives any screen.
 */
class Pushes(
    private val core: Core,
    private val pairing: PairingStore,
    private val store: NoticeStore,
    private val notifier: Notifier,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
) {
    /** The distributor gave an endpoint (new, or the same again): the machine is told. */
    fun endpoint(url: String): Job =
        scope.launch(io) {
            store.endpoint = url
            tell(url)
        }

    /** No endpoint any more (unregistered, or refused): the machine stops sending. */
    fun gone(): Job =
        scope.launch(io) {
            store.endpoint = null
            tell(null)
        }

    /**
     * Unpaired from [paired]: it is told to stop before the pairing is
     * gone from the store. Revoked there already, it does not listen.
     */
    fun unpaired(paired: Paired): Job =
        scope.launch(io) {
            store.endpoint = null
            tell(null, paired)
        }

    /** The kinds changed: the machine is told, with the endpoint it has. */
    fun kindsChanged(): Job = scope.launch(io) { store.endpoint?.let { tell(it) } }

    /** A message from the machine; what is not one is dropped. */
    fun message(content: ByteArray) {
        val notice =
            try {
                core.parseNotice(content)
            } catch (_: NoticeException) {
                return
            }
        notifier.show(notice)
    }

    private fun tell(
        endpoint: String?,
        paired: Paired? = (pairing.load() as? Stored.Found)?.paired,
    ) {
        paired ?: return
        val kinds = store.load().kinds.toList()
        // Unreachable now: told again with the next endpoint the distributor gives.
        core.connect(paired).use { client -> asking { client.setPush(endpoint, kinds) } }
    }
}

/**
 * Notices from the app's own looks at the machine, while it is open: the
 * same events, for a phone without a push distributor. With one, the
 * pushes say it and this keeps quiet, so nothing is told twice.
 */
class LocalNotices(
    private val core: Core,
    private val store: NoticeStore,
    private val notifier: Notifier,
) {
    private var before: List<Machine>? = null

    /** The machine as the app saw it just now. */
    fun seen(state: State) {
        val was = before
        before = state.machines
        if (was == null || store.endpoint != null) return
        core.noticesBetween(was, state.machines).forEach(notifier::show)
    }
}
