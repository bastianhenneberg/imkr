package dev.imkr.app.core

import uniffi.imkr_mobile.ImkrClient
import uniffi.imkr_mobile.ImkrClientInterface
import uniffi.imkr_mobile.Listener
import uniffi.imkr_mobile.ListenerInterface
import uniffi.imkr_mobile.Notice
import uniffi.imkr_mobile.NoticeKind
import uniffi.imkr_mobile.PairLink
import uniffi.imkr_mobile.Paired
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneWatch
import uniffi.imkr_mobile.PaneWatchInterface
import uniffi.imkr_mobile.StateWatch
import uniffi.imkr_mobile.StateWatchInterface
import uniffi.imkr_mobile.TalkWatch
import uniffi.imkr_mobile.TalkWatchInterface

/**
 * What the app asks of the Rust core outside a client: an interface, so the
 * ViewModels can be tested with a fake that never loads the native library.
 *
 * [pair] goes over the network and blocks: call it off the main thread.
 * The others only read what they are given, or make an object that does.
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

    /** The longest recording a client dictates, in seconds. */
    fun dictationLimitSeconds(): Int

    /** Reads a message the machine pushed; throws `NoticeException`. */
    fun parseNotice(message: ByteArray): Notice

    /**
     * The live connection to the paired machine, for notices of [kinds] after
     * the event [after]; it connects at its first `next()`. The caller closes it.
     */
    fun listen(
        paired: Paired,
        kinds: List<NoticeKind>,
        after: ULong?,
    ): Live
}

/** A connection to the paired machine, holding the core's object until closed. */
interface Client :
    ImkrClientInterface,
    AutoCloseable {
    /**
     * Pane [pane] of [session] on the machine (or on [host] behind it) watched
     * live, at this device's size [fit] if given; it connects at its first
     * `next()`. The caller closes it.
     */
    fun watch(
        host: String?,
        session: String,
        pane: ULong,
        fit: PaneFit?,
    ): Watch

    /** The machine's state watched live; it connects at its first `next()`. The caller closes it. */
    fun watchState(): StateFeed

    /**
     * What the agent in [pane] of [session] and its user said, followed live; it
     * connects at its first `next()`. The caller closes it.
     */
    fun watchTalk(
        host: String?,
        session: String,
        pane: ULong,
    ): TalkFeed
}

/** A pane watched live, holding the core's object until closed. */
interface Watch :
    PaneWatchInterface,
    AutoCloseable

/** The machine's state watched live, holding the core's object until closed. */
interface StateFeed :
    StateWatchInterface,
    AutoCloseable

/** A conversation followed live, holding the core's object until closed. */
interface TalkFeed :
    TalkWatchInterface,
    AutoCloseable {
    /** A feed that goes on where this one is, also once this one is stopped. The caller closes it. */
    fun goOn(): TalkFeed
}

/** The live connection to a machine, holding the core's object until closed. */
interface Live :
    ListenerInterface,
    AutoCloseable

/** The real core, through the UniFFI bindings. */
object RustCore : Core {
    override fun parsePairLink(text: String): PairLink = uniffi.imkr_mobile.parsePairLink(text)

    override fun pair(
        link: PairLink,
        deviceName: String,
    ): Paired = uniffi.imkr_mobile.pair(link, deviceName)

    override fun connect(paired: Paired): Client = RustClient(paired, ImkrClient(paired))

    override fun upgradeToTls(paired: Paired): Paired? = uniffi.imkr_mobile.upgradeToTls(paired)

    override fun dictationLimitSeconds(): Int = uniffi.imkr_mobile.dictationLimitSeconds().toInt()

    override fun parseNotice(message: ByteArray): Notice = uniffi.imkr_mobile.parseNotice(message)

    override fun listen(
        paired: Paired,
        kinds: List<NoticeKind>,
        after: ULong?,
    ): Live = RustLive(Listener(paired, kinds, after))
}

private class RustClient(
    private val paired: Paired,
    private val client: ImkrClient,
) : Client,
    ImkrClientInterface by client,
    AutoCloseable by client {
    override fun watch(
        host: String?,
        session: String,
        pane: ULong,
        fit: PaneFit?,
    ): Watch = RustWatch(PaneWatch(paired, host, session, pane, fit))

    override fun watchState(): StateFeed = RustStateFeed(StateWatch(paired))

    override fun watchTalk(
        host: String?,
        session: String,
        pane: ULong,
    ): TalkFeed = RustTalkFeed(TalkWatch(paired, host, session, pane))
}

private class RustTalkFeed(
    private val watch: TalkWatch,
) : TalkFeed,
    TalkWatchInterface by watch,
    AutoCloseable by watch {
    override fun goOn(): TalkFeed = RustTalkFeed(watch.again())
}

private class RustStateFeed(
    private val watch: StateWatch,
) : StateFeed,
    StateWatchInterface by watch,
    AutoCloseable by watch

private class RustLive(
    private val listener: Listener,
) : Live,
    ListenerInterface by listener,
    AutoCloseable by listener

private class RustWatch(
    private val watch: PaneWatch,
) : Watch,
    PaneWatchInterface by watch,
    AutoCloseable by watch
