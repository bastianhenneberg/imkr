package dev.imkr.app.pairing

import uniffi.imkr_mobile.Paired

/** Where the pairing with a machine is kept between starts of the app. */
interface PairingStore {
    fun load(): Stored

    fun save(paired: Paired)

    /** Forgets the pairing, its key included. */
    fun clear()
}

/** What [PairingStore.load] found. */
sealed interface Stored {
    /** Never paired, or unpaired. */
    data object Nothing : Stored

    data class Found(
        val paired: Paired,
    ) : Stored

    /**
     * A pairing was stored but cannot be read any more: its key is gone (a
     * restore onto another phone, a changed lock screen) or the file is
     * damaged. The device has to be paired again.
     */
    data object Lost : Stored
}
