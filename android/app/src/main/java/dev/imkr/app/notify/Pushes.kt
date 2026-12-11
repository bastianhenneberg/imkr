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
import uniffi.imkr_mobile.PushTarget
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
    /** The distributor gave an endpoint and keys (new, or the same again): the machine is told. */
    fun endpoint(target: PushTarget): Job =
        scope.launch(io) {
            store.target = target
            tell(target)
        }

    /** No endpoint any more (unregistered, or refused): the machine stops sending. */
    fun gone(): Job =
        scope.launch(io) {
            store.target = null
            tell(null)
        }

    /**
     * Unpaired from [paired]: it is told to stop before the pairing is
     * gone from the store. Revoked there already, it does not listen.
     */
    fun unpaired(paired: Paired): Job =
        scope.launch(io) {
            store.target = null
            tell(null, paired)
        }

    /** The kinds changed: the machine is told, with the endpoint it has. */
    fun kindsChanged(): Job = scope.launch(io) { store.target?.let { tell(it) } }

    /**
     * A message from the machine; what is not one is dropped. The machine
     * encrypts everything for this phone (RFC 8291): a message the connector
     * did not [decrypted] came from someone else who knows the endpoint.
     */
    fun message(
        content: ByteArray,
        decrypted: Boolean,
    ) {
        if (!decrypted) return
        val notice =
            try {
                core.parseNotice(content)
            } catch (_: NoticeException) {
                return
            }
        notifier.show(notice)
    }

    private fun tell(
        target: PushTarget?,
        paired: Paired? = (pairing.load() as? Stored.Found)?.paired,
    ) {
        paired ?: return
        val kinds = store.load().kinds.toList()
        // Unreachable now: told again with the next endpoint the distributor gives.
        core.connect(paired).use { client -> asking { client.setPush(target, kinds) } }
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
        if (was == null || store.target != null) return
        core.noticesBetween(was, state.machines).forEach(notifier::show)
    }
}
