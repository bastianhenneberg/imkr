package dev.imkr.app.pairing

import uniffi.imkr_mobile.Paired

/**
 * The one pairing store the whole app shares — screens, live service, pushes —
 * over [stored], the one on disk:
 *
 * - One call at a time. Right after an update the screen and the live service
 *   start together and both read; on a phone whose key lives in a secure chip
 *   (StrongBox) the Keystore may fail one of two operations at once, and a
 *   pairing read as unreadable by the screen while the service read it fine.
 * - Read once, kept. Until it is saved anew or cleared, the pairing this
 *   process has read is the pairing: a later read that fails does not take it
 *   away from a part of the app that has not read it yet.
 */
class SharedPairingStore(
    private val stored: PairingStore,
) : PairingStore {
    private var known: Paired? = null

    @Synchronized
    override fun load(): Stored {
        known?.let { return Stored.Found(it) }
        return stored.load().also { if (it is Stored.Found) known = it.paired }
    }

    @Synchronized
    override fun save(paired: Paired) {
        known = null
        stored.save(paired)
        known = paired
    }

    @Synchronized
    override fun clear() {
        known = null
        stored.clear()
    }
}
