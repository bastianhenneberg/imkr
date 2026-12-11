package dev.imkr.app.core

import uniffi.imkr_mobile.ImkrClient
import uniffi.imkr_mobile.ImkrClientInterface
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.Notice
import uniffi.imkr_mobile.PairLink
import uniffi.imkr_mobile.Paired

/**
 * What the app asks of the Rust core outside a client: an interface, so the
 * ViewModels can be tested with a fake that never loads the native library.
 *
 * [pair] goes over the network and blocks: call it off the main thread.
 * The others only read what they are given.
 */
interface Core {
    /** Reads a pasted or opened pairing link; throws `PairLinkException`. */
    fun parsePairLink(text: String): PairLink

    /** Pairs this device with the machine of [link]; throws `ClientException`. */
    fun pair(
        link: PairLink,
        deviceName: String,
    ): Paired

    /** A client for the paired machine; the caller closes it. */
    fun connect(paired: Paired): Client

    /**
     * Moves a pairing from before TLS to TLS: the pairing to store from now on, or
     * `null` when there is nothing to move. Throws `ClientException`.
     */
    fun upgradeToTls(paired: Paired): Paired?

    /** Reads a message the machine pushed; throws `NoticeException`. */
    fun parseNotice(message: ByteArray): Notice

    /** What changed for the agents between two looks at the machines. */
    fun noticesBetween(
        before: List<Machine>,
        after: List<Machine>,
    ): List<Notice>
}

/** A connection to the paired machine, holding the core's object until closed. */
interface Client :
    ImkrClientInterface,
    AutoCloseable

/** The real core, through the UniFFI bindings. */
object RustCore : Core {
    override fun parsePairLink(text: String): PairLink = uniffi.imkr_mobile.parsePairLink(text)

    override fun pair(
        link: PairLink,
        deviceName: String,
    ): Paired = uniffi.imkr_mobile.pair(link, deviceName)

    override fun connect(paired: Paired): Client = RustClient(ImkrClient(paired))

    override fun upgradeToTls(paired: Paired): Paired? = uniffi.imkr_mobile.upgradeToTls(paired)

    override fun parseNotice(message: ByteArray): Notice = uniffi.imkr_mobile.parseNotice(message)

    override fun noticesBetween(
        before: List<Machine>,
        after: List<Machine>,
    ): List<Notice> = uniffi.imkr_mobile.noticesBetween(before, after)
}

private class RustClient(
    private val client: ImkrClient,
) : Client,
    ImkrClientInterface by client,
    AutoCloseable by client
