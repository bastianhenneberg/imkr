package dev.imkr.app

import dev.imkr.app.core.Client
import dev.imkr.app.core.Core
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import uniffi.imkr_mobile.Host
import uniffi.imkr_mobile.PairLink
import uniffi.imkr_mobile.PairLinkException
import uniffi.imkr_mobile.Paired
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.State

const val GOOD_LINK = "http://100.64.1.2:7681/pair?code=abc123"

val LINK = PairLink(host = "100.64.1.2", port = 7681u, code = "abc123")

fun paired(machine: String = "proofbox") =
    Paired(token = "secret-token", name = "Pixel", machine = machine, host = "100.64.1.2", port = 7681u)

/** The core without the native library: answers as told. */
class FakeCore : Core {
    /** What `pair` does: return a pairing or throw. */
    var pairing: () -> Paired = { paired() }
    val pairedAs = mutableListOf<Pair<PairLink, String>>()
    var client = FakeClient()
    val connected = mutableListOf<Paired>()

    override fun parsePairLink(text: String): PairLink =
        when {
            text.trim() == GOOD_LINK -> LINK
            text.startsWith("http://100.64.1.2:7681/pair") -> throw PairLinkException.MissingCode()
            else -> throw PairLinkException.NotAPairLink()
        }

    override fun pair(
        link: PairLink,
        deviceName: String,
    ): Paired {
        pairedAs += link to deviceName
        return pairing()
    }

    override fun connect(paired: Paired): Client {
        connected += paired
        return client
    }
}

val CODEX = Pane(4u, "codex", "notes", "working", 7u, "", "")

/** A machine with an agent waiting, a shell, a stopped session, and another machine. */
val STATE =
    State(
        machine = "proofbox",
        version = "0.21.151",
        sessions =
            listOf(
                Session(
                    name = "work",
                    dormant = null,
                    panes =
                        listOf(
                            Pane(1u, "claude", "imkr", "blocked", 125u, "Reviewing the diff", "Allow? (y/n)"),
                            Pane(2u, "zsh", "imkr", "", 0u, "", ""),
                        ),
                ),
                Session(name = "old", dormant = "stopped", panes = emptyList()),
            ),
        hosts =
            listOf(
                Host(
                    host = "laptop",
                    sessions = listOf(Session("notes", null, listOf(CODEX))),
                ),
            ),
    )

class FakeClient : Client {
    var answer: () -> State = { STATE }
    var calls = 0
    var closed = false
    val sent = mutableListOf<List<Any?>>()

    /** What `read` gives: the pane's text, or throws. */
    var screen: () -> String = { "$ ls\nREADME.md\n$ " }
    val reads = mutableListOf<List<Any?>>()

    /** What `send` and `keys` do besides noting the call: nothing, or throw. */
    var typing: () -> Unit = {}
    val keyed = mutableListOf<List<Any?>>()

    override fun state(): State {
        calls++
        return answer()
    }

    override fun send(
        host: String?,
        session: String,
        pane: ULong,
        text: String,
        enter: Boolean,
    ) {
        sent += listOf(host, session, pane, text, enter)
        typing()
    }

    override fun keys(
        host: String?,
        session: String,
        pane: ULong,
        keys: List<PaneKey>,
    ) {
        keyed += listOf(host, session, pane, keys)
        typing()
    }

    override fun read(
        host: String?,
        session: String,
        pane: ULong,
    ): String {
        reads += listOf(host, session, pane)
        return screen()
    }

    override fun close() {
        closed = true
    }
}

class FakeStore(
    var stored: Stored = Stored.Nothing,
) : PairingStore {
    var cleared = 0

    override fun load(): Stored = stored

    override fun save(paired: Paired) {
        stored = Stored.Found(paired)
    }

    override fun clear() {
        cleared++
        stored = Stored.Nothing
    }
}
