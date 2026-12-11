package dev.imkr.app.pairing

/** What the pairing screen can be asked to do. */
interface PairActions {
    fun onLinkChange(text: String)

    fun onReadLink()

    fun onEditLink()

    fun onDeviceNameChange(name: String)

    fun onConfirm()

    /** Shows why the stored pairing could not be read. */
    fun onDetails()
}
