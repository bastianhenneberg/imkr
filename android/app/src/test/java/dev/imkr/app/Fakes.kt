package dev.imkr.app

import dev.imkr.app.core.Client
import dev.imkr.app.core.Core
import dev.imkr.app.core.Live
import dev.imkr.app.core.StateFeed
import dev.imkr.app.core.TalkFeed
import dev.imkr.app.core.Watch
import dev.imkr.app.notify.NoticeChoice
import dev.imkr.app.notify.NoticeStore
import dev.imkr.app.pairing.PairingLog
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.pairing.Stored
import dev.imkr.app.pane.Drafts
import dev.imkr.app.pane.Microphone
import dev.imkr.app.pane.MicrophoneException
import dev.imkr.app.pane.PaneAddress
import dev.imkr.app.pane.PhoneSizeStore
import dev.imkr.app.sessions.FoldStore
import dev.imkr.app.sessions.ListFilter
import dev.imkr.app.sessions.STATE_ORDER
import dev.imkr.app.talk.TalkChoice
import dev.imkr.app.talk.said
import dev.imkr.app.talk.talk
import kotlinx.coroutines.delay
import uniffi.imkr_mobile.AgentDot
import uniffi.imkr_mobile.AgentState
import uniffi.imkr_mobile.ClientException
import uniffi.imkr_mobile.CloseTarget
import uniffi.imkr_mobile.KeeperAnswer
import uniffi.imkr_mobile.LaterMark
import uniffi.imkr_mobile.LiveEvent
import uniffi.imkr_mobile.LiveException
import uniffi.imkr_mobile.Machine
import uniffi.imkr_mobile.NewPane
import uniffi.imkr_mobile.NewSession
import uniffi.imkr_mobile.NotepadEdit
import uniffi.imkr_mobile.Notice
import uniffi.imkr_mobile.NoticeException
import uniffi.imkr_mobile.NoticeKind
import uniffi.imkr_mobile.PairLink
import uniffi.imkr_mobile.PairLinkException
import uniffi.imkr_mobile.Paired
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneFit
import uniffi.imkr_mobile.PaneKey
import uniffi.imkr_mobile.PaneNote
import uniffi.imkr_mobile.PaneRect
import uniffi.imkr_mobile.PaneScreen
import uniffi.imkr_mobile.PaneSpan
import uniffi.imkr_mobile.PaneSplit
import uniffi.imkr_mobile.PaneUpdate
import uniffi.imkr_mobile.PushTarget
import uniffi.imkr_mobile.Session
import uniffi.imkr_mobile.SessionBoard
import uniffi.imkr_mobile.StartedSession
import uniffi.imkr_mobile.State
import uniffi.imkr_mobile.Talk
import uniffi.imkr_mobile.TalkUpdate
import uniffi.imkr_mobile.TalkWatch
import uniffi.imkr_mobile.TalkWhole
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.LinkedBlockingQueue

const val GOOD_LINK = "http://100.64.1.2:7681/pair?code=abc123"

val LINK = PairLink(host = "100.64.1.2", port = 7681u, code = "abc123", fingerprint = null)

/** A pairing from before TLS: no certificate fingerprint. */
fun paired(machine: String = "proofbox") =
    Paired(
        token = "secret-token",
        name = "Pixel",
        machine = machine,
        host = "100.64.1.2",
        port = 7681u,
        fingerprint = null,
    )

/** The same pairing over TLS, as the core moves it. */
fun pairedOverTls() = paired().copy(port = 4658u, fingerprint = "ab".repeat(32))

/** The core without the native library: answers as told. */
class FakeCore : Core {
    /** What `pair` does: return a pairing or throw. */
    var pairing: () -> Paired = { paired() }
    val pairedAs = mutableListOf<Pair<PairLink, String>>()
    var client = FakeClient()
    val connected = mutableListOf<Paired>()

    /** The client a connection gets: [client], unless a test gives each its own. */
    var connecting: (Paired) -> FakeClient = { client }

    /** What `upgradeToTls` does: return the moved pairing, null, or throw. */
    var upgrading: (Paired) -> Paired? = { null }
    val upgraded = mutableListOf<Paired>()

    override fun parsePairLink(text: String): PairLink =
        when {
            text.trim() == GOOD_LINK -> LINK
            text.contains("&fp=bad") -> throw PairLinkException.BadCertificate()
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
        return connecting(paired)
    }

    override fun upgradeToTls(paired: Paired): Paired? {
        upgraded += paired
        return upgrading(paired)
    }

    /** What a push of "blocked" reads as; anything else is not a notice. */
    var pushed = NOTICE

    override fun dictationLimitSeconds(): Int = 120

    override fun parseNotice(message: ByteArray): Notice =
        if (message.decodeToString() == "blocked") pushed else throw NoticeException.NotANotice()

    /** The live connection `listen` gives, and what it was asked. */
    var live = FakeLive()
    val listened = mutableListOf<Triple<Paired, List<NoticeKind>, ULong?>>()

    override fun listen(
        paired: Paired,
        kinds: List<NoticeKind>,
        after: ULong?,
    ): Live {
        listened += Triple(paired, kinds, after)
        return live
    }
}

/**
 * A live connection that gives [events] one by one, then ends as [end] says.
 * Used after [close] it throws, as the core's generated object does.
 */
class FakeLive(
    vararg events: LiveEvent,
    private val end: LiveException = LiveException.Stopped(),
) : Live {
    private val left = ArrayDeque(events.toList())
    var retried = 0
    var stopped = false
    var closed = false

    override fun next(): LiveEvent = left.removeFirstOrNull() ?: throw end

    override fun retryNow() {
        check(!closed) { DESTROYED }
        retried++
    }

    override fun stop() {
        check(!closed) { DESTROYED }
        stopped = true
    }

    private companion object {
        /** What the generated bindings say for a call on a closed object. */
        const val DESTROYED = "Listener object has already been destroyed"
    }

    override fun close() {
        closed = true
    }
}

/** An agent waiting in pane 7 of session php on workstation, as the core reads it. */
val NOTICE =
    Notice(
        kind = NoticeKind.WAITING,
        machine = "workstation",
        host = null,
        session = "php",
        pane = 7u,
        window = 2u,
        agent = "claude",
        text = "needs you",
        id = null,
        question = null,
    )

/** Notification settings and push target kept in memory. */
class FakeNoticeStore(
    var choice: NoticeChoice = NoticeChoice(on = true),
    override var target: PushTarget? = null,
) : NoticeStore {
    /** Where the live connection got to, by machine. */
    val afters = mutableMapOf<String, ULong>()
    private val seen = mutableSetOf<Pair<String, ULong>>()

    override fun load(): NoticeChoice = choice

    override fun save(choice: NoticeChoice) {
        this.choice = choice
    }

    override fun after(machine: String): ULong? = afters[machine]

    override fun keepAfter(
        machine: String,
        id: ULong,
    ) {
        afters[machine] = id
    }

    override fun firstTime(
        machine: String,
        id: ULong,
    ): Boolean = seen.add(machine to id)
}

/** A pane of a fake session, running no agent. */
fun pane(
    id: Int,
    program: String,
    window: Int,
    dir: String,
) = Pane(id.toULong(), program, window.toUByte(), dir, null, 0u, "", null, 0u)

/** This pane, its agent [state] for [since] seconds, its title [title]. */
fun Pane.doing(
    state: AgentState,
    since: Int,
    title: String = "",
) = copy(agent = state, since = since.toULong(), title = title)

/** A fake session at the top of its machine, its dots from its agents. */
fun session(
    name: String,
    vararg panes: Pane,
) = Session(
    host = null,
    name = name,
    dormant = null,
    keeper = false,
    questions = 0u,
    depth = 0u,
    elsewhere = null,
    by = null,
    later = null,
    // In the core's order (mobile/core `dots`), the TUI's too (`protocol::sort_dots`):
    // most urgent first, then by window.
    dots =
        panes
            .mapNotNull { p -> p.agent?.let { AgentDot(it, p.window) } }
            .sortedWith(compareBy({ STATE_ORDER.indexOf(it.state) }, { it.window })),
    panes = panes.toList(),
)

/** This state, its session [name] marked "later at the computer" from [by]. */
fun State.markedLater(
    name: String,
    by: String = "pixel",
) = copy(
    machines =
        machines.map { machine ->
            machine.copy(
                sessions =
                    machine.sessions.map {
                        if (it.name == name) it.copy(later = LaterMark(1_796_000_000u, by)) else it
                    },
            )
        },
)

/** This pane, where the machine lays it out in its window. */
fun Pane.at(
    x: Int,
    y: Int,
    w: Int,
    h: Int,
) = copy(rect = PaneRect(x.toUShort(), y.toUShort(), w.toUShort(), h.toUShort()))

/**
 * A session as the computer shows it: window 1 split in three (an agent on the
 * left, a shell and a build on the right, one above the other), window 2 with
 * one agent waiting.
 */
val SPLIT =
    session(
        "android-fenster",
        pane(0, "claude", 1, "fenster").doing(AgentState.WORKING, 40).at(0, 0, 100, 50),
        pane(1, "zsh", 1, "fenster").at(101, 0, 99, 24),
        pane(2, "cargo", 1, "fenster").at(101, 25, 99, 25),
        pane(3, "codex", 2, "docs").doing(AgentState.BLOCKED, 12).at(0, 0, 200, 50),
    )

/** The closed and stopped sessions of the fake state. */
private val CLOSED = listOf("apple-shell", "brain-sync", "docs-build", "old-review", "web-port")

/**
 * The paired machine with a keeper, a bee under it, that bee's own bee and five closed
 * sessions; another machine with an agent done and one failed; one that is
 * off; one with no sessions. Every agent state shows once at least.
 */
val STATE =
    State(
        machine = "codingmachine",
        version = "0.21.153",
        device = null,
        machines =
            listOf(
                Machine(
                    host = null,
                    name = "codingmachine",
                    problem = null,
                    sessions =
                        listOf(
                            session(
                                "imkr",
                                pane(0, "claude", 1, "imkr").doing(AgentState.WORKING, 75, "Orchestrating the bees"),
                                pane(1, "zsh", 2, "imkr"),
                            ).copy(keeper = true, questions = 1u),
                            session(
                                "android4-design",
                                pane(0, "claude", 1, "android4-design").doing(AgentState.BLOCKED, 125, REVIEWING),
                                pane(2, "zsh", 2, "android4-design"),
                            ).copy(depth = 1u),
                            session(
                                "android4-review",
                                pane(0, "codex", 1, "android4-review").doing(AgentState.IDLE, 3_700),
                            ).copy(depth = 2u),
                        ),
                    closed =
                        CLOSED.mapIndexed { i, name ->
                            session(name).copy(dormant = if (i % 2 == 0) "closed" else "stopped")
                        },
                ),
                Machine(
                    host = "laptop",
                    name = "laptop",
                    problem = null,
                    sessions =
                        listOf(
                            session(
                                "site",
                                pane(4, "claude", 2, "site").doing(AgentState.DONE, 30, "Ship the landing page"),
                            ).copy(host = "laptop"),
                            session(
                                "notes",
                                pane(5, "codex", 3, "notes").doing(AgentState.FAILED, 9),
                            ).copy(host = "laptop", by = "by desktop:imker/0"),
                        ),
                    closed = emptyList(),
                ),
                empty("desktop", problem = OFFLINE),
                empty("kiserver"),
            ),
    )

/**
 * [STATE] with a session of its own after the keeper and its bees on the
 * paired machine: the gap between a machine's sessions under an open keeper.
 */
val KEEPER_THEN_SESSION =
    STATE.copy(
        machines =
            STATE.machines.mapIndexed { i, machine ->
                if (i > 0) {
                    machine
                } else {
                    machine.copy(
                        sessions = machine.sessions + session("web", pane(6, "zsh", 1, "web")),
                    )
                }
            },
    )

/**
 * [STATE] with three sessions that wait: the keeper imkr asks, android4-design
 * is blocked, and on laptop "review" is blocked in its second window.
 */
val WAITING_STATE =
    STATE.copy(
        machines =
            STATE.machines.map { machine ->
                if (machine.name != "laptop") {
                    machine
                } else {
                    val review =
                        session(
                            "review",
                            pane(6, "zsh", 1, "review"),
                            pane(7, "claude", 2, "review").doing(AgentState.BLOCKED, 40, "Allow the push?"),
                        ).copy(host = "laptop")
                    machine.copy(sessions = machine.sessions + review)
                }
            },
    )

/** [STATE] with nothing that waits: the keeper's question answered, the blocked agent idle. */
val NOTHING_WAITS =
    STATE.copy(
        machines =
            STATE.machines.map { machine ->
                machine.copy(
                    sessions =
                        machine.sessions.map { session ->
                            session.copy(
                                questions = 0u,
                                panes =
                                    session.panes.map {
                                        if (it.agent == AgentState.BLOCKED) it.copy(agent = AgentState.IDLE) else it
                                    },
                                dots =
                                    session.dots.map {
                                        if (it.state == AgentState.BLOCKED) it.copy(state = AgentState.IDLE) else it
                                    },
                            )
                        },
                )
            },
    )

/** What the core says of a machine that does not answer. */
private const val OFFLINE = "offline"

private const val REVIEWING = "Reviewing the diff"

/** Another machine without sessions, that answered or said [problem]. */
private fun empty(
    name: String,
    problem: String? = null,
) = Machine(host = name, name = name, problem = problem, sessions = emptyList(), closed = emptyList())

/** Drafts in memory. */
class FakeDrafts : Drafts {
    val kept = ConcurrentHashMap<PaneAddress, String>()

    override fun of(at: PaneAddress): String = kept[at].orEmpty()

    override fun keep(
        at: PaneAddress,
        text: String,
    ) {
        if (text.isEmpty()) kept.remove(at) else kept[at] = text
    }

    override fun clear() = kept.clear()
}

/** The panes that show the conversation, kept in memory. */
class FakeTalkChoice : TalkChoice {
    val chosen = mutableSetOf<PaneAddress>()

    override fun of(at: PaneAddress): Boolean = at in chosen

    override fun choose(
        at: PaneAddress,
        talk: Boolean,
    ) {
        if (talk) chosen += at else chosen -= at
    }

    override fun clear() = chosen.clear()
}

/** Folds kept in memory, as preferences keep them across restarts. */
class FakePhoneSizeStore(
    var on: Boolean = true,
) : PhoneSizeStore {
    override fun load(): Boolean = on

    override fun save(on: Boolean) {
        this.on = on
    }
}

class FakeFoldStore : FoldStore {
    val stored = mutableMapOf<String, Boolean>()
    var filter = ListFilter()

    override fun loadFilter(): ListFilter = filter

    override fun saveFilter(filter: ListFilter) {
        this.filter = filter
    }

    override fun load(): Map<String, Boolean> = stored.toMap()

    override fun save(
        key: String,
        open: Boolean,
    ) {
        stored[key] = open
    }
}

class FakeClient : Client {
    var answer: () -> State = { STATE }
    var calls = 0
    var closed = false
    val sent = mutableListOf<List<Any?>>()

    /** What `read` gives: the pane's text, or throws, and how it looks. */
    var screen: () -> String = { "$ ls\nREADME.md\n$ " }
    var spans: List<PaneSpan> = emptyList()
    val reads = mutableListOf<List<Any?>>()

    /** What `send` and `keys` do besides noting the call: nothing, or throw. */
    var typing: () -> Unit = {}
    val keyed = mutableListOf<List<Any?>>()

    /** What `send` and `keys` typed, text or keys, in the order they were called. */
    val inOrder = mutableListOf<Any>()

    /** Which of these calls said that no dialog is seen where it was typed. */
    val saidNoDialog = mutableListOf<Boolean>()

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
        noDialog: Boolean,
    ) {
        sent += listOf(host, session, pane, text, enter)
        saidNoDialog += noDialog
        inOrder += text
        typing()
    }

    override fun keys(
        host: String?,
        session: String,
        pane: ULong,
        keys: List<PaneKey>,
        noDialog: Boolean,
    ) {
        keyed += listOf(host, session, pane, keys)
        saidNoDialog += noDialog
        inOrder.add(keys)
        typing()
    }

    override fun read(
        host: String?,
        session: String,
        pane: ULong,
        fit: PaneFit?,
    ): PaneScreen {
        reads += listOf(host, session, pane)
        fits += fit
        return PaneScreen(screen(), spans)
    }

    /** The watches made, the newest last; each gets what [watching] puts in, and waits if [waits]. */
    val watches = mutableListOf<FakeWatch>()
    var watching: (FakeWatch) -> Unit = {}
    var waits = false

    override fun watch(
        host: String?,
        session: String,
        pane: ULong,
        fit: PaneFit?,
    ): Watch =
        FakeWatch(fit, waits).also {
            watches += it
            watching(it)
        }

    /**
     * The state watches made, the newest last; each gets what [watchingState] puts
     * in. Unless a test says otherwise the machine is too old to watch the state,
     * and it is asked for instead.
     */
    val stateFeeds = mutableListOf<FakeStateFeed>()
    var watchingState: (FakeStateFeed) -> Unit = { it.states.put(FakeStateFeed.TOO_OLD) }

    override fun watchState(): StateFeed =
        FakeStateFeed().also {
            stateFeeds += it
            watchingState(it)
        }

    /** The conversations followed, and what the machine sends on each: as an old one unless set. */
    val talkFeeds = mutableListOf<FakeTalkFeed>()
    var talking: (FakeTalkFeed) -> Unit = { it.updates.put(FakeTalkFeed.TOO_OLD) }

    /** What the machine has from before. */
    var olderTalk: () -> Talk = { talk() }

    override fun watchTalk(
        host: String?,
        session: String,
        pane: ULong,
    ): TalkFeed = FakeTalkFeed(this)

    /** The rows and steps asked for whole, and the answer. */
    val opened = mutableListOf<ULong>()
    var entry: () -> TalkWhole = { TalkWhole.Row(listOf(said(1, "all of it"))) }

    override fun talkEntry(
        host: String?,
        session: String,
        pane: ULong,
        order: ULong,
    ): TalkWhole {
        opened += order
        return entry()
    }

    /** The size asked for with each read, in step with [reads]. */
    val fits = mutableListOf<PaneFit?>()

    /**
     * The panes given their own size back, and whether the client was closed by then;
     * written on whatever thread runs the core's calls, so safe to read from the test's.
     */
    val released = CopyOnWriteArrayList<List<Any?>>()

    override fun release(
        host: String?,
        session: String,
        pane: ULong,
    ) {
        released += listOf(host, session, pane, closed)
    }

    /** The wheel turned: host, session, pane and notches, as asked. */
    val scrolled = CopyOnWriteArrayList<List<Any?>>()

    /** What `scroll` answers: whether the program took the wheel, or throws. */
    var scrolling: (Int) -> Boolean = { true }

    override fun scroll(
        host: String?,
        session: String,
        pane: ULong,
        lines: Int,
    ): Boolean {
        scrolled += listOf(host, session, pane, lines)
        return scrolling(lines)
    }

    /** What `questions` gives: the board of a session, or throws. */
    var board: () -> SessionBoard = { SessionBoard(emptyList(), emptyList(), emptyList()) }

    /** The questions answered: host, session, number and text; what `answerQuestion` does besides. */
    val answered = mutableListOf<List<Any?>>()
    var answering: () -> Unit = {}

    override fun questions(
        host: String?,
        session: String,
    ): SessionBoard = board()

    override fun answerQuestion(
        host: String?,
        session: String,
        id: UInt,
        text: String,
    ) {
        answered += listOf(host, session, id, text)
        answering()
    }

    /** What `answers` gives: a keeper's answers, or throws. */
    var keeperAnswers: () -> List<KeeperAnswer> = { emptyList() }

    /** The replies sent: host, session, answer and text; what `reply` does besides. */
    val replies = mutableListOf<List<Any?>>()
    var replying: () -> Unit = {}

    override fun answers(
        host: String?,
        session: String,
    ): List<KeeperAnswer> = keeperAnswers()

    override fun reply(
        host: String?,
        session: String,
        id: UInt,
        text: String,
    ) {
        replies += listOf(host, session, id, text)
        replying()
    }

    /** Whether the machine turns speech into text, or throws. */
    var dictating: () -> Boolean = { false }

    /** The recordings sent and their rate; what `dictate` answers, or throws. */
    val dictated = mutableListOf<Pair<ByteArray, UInt>>()
    var spoken: () -> String = { "" }

    override fun dictation(): Boolean = dictating()

    override fun dictate(
        pcm: ByteArray,
        sampleRate: UInt,
    ): String {
        dictated += pcm to sampleRate
        return spoken()
    }

    /** What `setPush` was told: target and kinds. */
    val pushes = mutableListOf<Pair<PushTarget?, List<NoticeKind>>>()

    override fun setPush(
        target: PushTarget?,
        kinds: List<NoticeKind>,
    ): List<NoticeKind> {
        pushes += target to kinds
        return kinds
    }

    /** The marks set or taken off: host, session, on; what `setLater` does besides. */
    val marked = mutableListOf<List<Any?>>()
    var marking: () -> Unit = {}

    override fun setLater(
        host: String?,
        session: String,
        on: Boolean,
    ) {
        marked += listOf(host, session, on)
        marking()
    }

    /** The notepad as the machine keeps it; the edits asked for; what `notepad` does before answering. */
    val notes = mutableListOf<PaneNote>()
    val edits = mutableListOf<NotepadEdit?>()
    var noting: (NotepadEdit?) -> Unit = {}

    override fun notepad(
        host: String?,
        session: String,
        pane: ULong,
        edit: NotepadEdit?,
    ): List<PaneNote> {
        edits += edit
        noting(edit)
        when (edit) {
            is NotepadEdit.Add -> notes += PaneNote(edit.text, false)
            is NotepadEdit.Send -> notes[edit.index.toInt()] = notes[edit.index.toInt()].copy(sent = true)
            is NotepadEdit.Remove -> notes.removeAt(edit.index.toInt())
            null -> Unit
        }
        return notes.toList()
    }

    /** The folders asked for, as (host, dir); what `folders` answers, or throws. */
    val listed = mutableListOf<Pair<String?, String>>()
    var folders: (String) -> List<String> = { listOf("api", "site") }

    override fun folders(
        host: String?,
        dir: String,
    ): List<String> {
        listed += host to dir
        return folders(dir)
    }

    /** The sessions asked for; what `startSession` answers, or throws. */
    val starts = mutableListOf<NewSession>()
    var starting: (NewSession) -> StartedSession = {
        val name = it.name ?: it.dir.substringAfterLast('/')
        StartedSession(it.host, name, 0u, asking = false, sent = it.message != null)
    }

    override fun startSession(asked: NewSession): StartedSession {
        starts += asked
        return starting(asked)
    }

    /** The splits asked for: host, session, pane, how; what `split` answers, or throws. */
    val splits = mutableListOf<List<Any?>>()
    var splitting: () -> NewPane = { NewPane(9u, 1u) }

    override fun split(
        host: String?,
        session: String,
        pane: ULong,
        how: PaneSplit,
    ): NewPane {
        splits += listOf(host, session, pane, how)
        return splitting()
    }

    /** What was closed: host, session, target; what `shut` does besides, or throws. */
    val shuts = mutableListOf<List<Any?>>()
    var shutting: () -> Unit = {}

    override fun shut(
        host: String?,
        session: String,
        what: CloseTarget,
    ) {
        shuts += listOf(host, session, what)
        shutting()
    }

    override fun close() {
        closed = true
    }
}

/** A pairing log in memory. */
class FakeLog : PairingLog {
    private val lines = mutableListOf<String>()

    override fun note(event: String) {
        lines += event
    }

    override fun text(): String = lines.joinToString("\n")
}

/** A pairing store holding [stored]; its first [unreadable] reads find it [Stored.Lost]. */
class FakeStore(
    var stored: Stored = Stored.Nothing,
    private var unreadable: Int = 0,
) : PairingStore {
    var cleared = 0
    var reads = 0

    override fun load(): Stored {
        reads++
        if (unreadable == 0) return stored
        unreadable--
        return Stored.Lost
    }

    /** The next [times] reads find it [Stored.Lost]. */
    fun unreadable(times: Int) {
        unreadable = times
    }

    override fun save(paired: Paired) {
        stored = Stored.Found(paired)
    }

    override fun clear() {
        cleared++
        stored = Stored.Nothing
    }
}

/**
 * A pane watched at [fit]: `next` gives what is put into [updates], one after
 * the other. With nothing left it gives `null` (as if stopped), or with
 * [waits] it waits for more or for `stop`, as the core does.
 */
class FakeWatch(
    val fit: PaneFit?,
    private val waits: Boolean = false,
) : Watch {
    val updates = LinkedBlockingQueue<() -> PaneUpdate?>()

    @Volatile var stopped = false

    @Volatile var closed = false

    override fun next(): PaneUpdate? {
        if (stopped) return null
        val update = if (waits) updates.take() else updates.poll()
        return update?.invoke()
    }

    override fun stop() {
        stopped = true
        updates.put { null }
    }

    override fun close() {
        closed = true
    }

    companion object {
        /** A machine whose imkr has no /api/watch. */
        val TOO_OLD: () -> PaneUpdate? = {
            throw ClientException.Server(404u, "the machine's imkr is too old to watch a pane")
        }
    }
}

/**
 * The machine's state watched: `next` gives what is put into [states], one
 * after the other, waiting for more or for `stop`, as the core does; `current`
 * gives [current]: the last state given, unless the test put another there.
 */
class FakeStateFeed : StateFeed {
    val states = LinkedBlockingQueue<() -> State?>()

    @Volatile var current: State? = null

    @Volatile var stopped = false

    @Volatile var closed = false

    override fun next(): State? {
        if (stopped) return null
        return states.take().invoke()?.also { current = it }
    }

    override fun current(): State? = current

    override fun stop() {
        stopped = true
        states.put { null }
    }

    override fun close() {
        closed = true
    }

    companion object {
        /** A machine whose imkr has no /api/state/live. */
        val TOO_OLD: () -> State? = {
            throw ClientException.Server(404u, "the machine's imkr is too old to watch the sessions")
        }
    }
}

/**
 * A microphone that hears [heard] while held: it records until the button is let go
 * (checked as often as the test's clock moves), or throws [failure].
 */
class FakeMicrophone : Microphone {
    var heard = ByteArray(Microphone.BYTES_PER_SECOND)
    var failure: MicrophoneException? = null

    /** Recordings started, and how many of them are still running. */
    var started = 0
    var running = 0

    override suspend fun record(
        limitBytes: Int,
        keepGoing: () -> Boolean,
    ): ByteArray {
        started++
        failure?.let { throw it }
        running++
        try {
            while (keepGoing() && heard.size < limitBytes) delay(POLL_MS)
        } finally {
            running--
        }
        return heard.copyOf(minOf(heard.size, limitBytes))
    }

    private companion object {
        const val POLL_MS = 10L
    }
}

/** Two minutes at the microphone's rate, as the core limits a recording. */
const val DICTATION_BYTES = 120 * Microphone.BYTES_PER_SECOND

/**
 * A conversation followed: each [goOn] is a connection of its own, noted in
 * the client's `talkFeeds`, and gives what is put into [updates] one after the
 * other, waiting for more or for `stop` as the core does.
 */
class FakeTalkFeed(
    private val client: FakeClient,
) : TalkFeed {
    val updates = LinkedBlockingQueue<() -> TalkUpdate?>()

    @Volatile var stopped = false

    @Volatile var closed = false

    override fun goOn(): TalkFeed =
        FakeTalkFeed(client).also {
            client.talkFeeds += it
            client.talking(it)
        }

    override fun again(): TalkWatch = error("the app goes on with goOn")

    override fun next(): TalkUpdate? = updates.take().invoke()

    override fun older(): Talk = client.olderTalk()

    override fun stop() {
        stopped = true
        updates.put { null }
    }

    override fun close() {
        closed = true
    }

    companion object {
        /** A machine whose imkr has no /api/conversation. */
        val TOO_OLD: () -> TalkUpdate? = {
            throw ClientException.Server(404u, "the machine's imkr is too old to tell a conversation")
        }
    }
}
