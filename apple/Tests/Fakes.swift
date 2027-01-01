import Foundation
import ImkrCore

@testable import Imkr

// Fakes of the core for the models' tests: nothing here touches the network
// (Android: app/src/test/.../Fakes.kt). Their state is shared with the
// threads `Blocking` runs calls on, so each guards it with a lock.

let paired = Paired(
    token: String(repeating: "t", count: 64), name: "iPhone", machine: "proofbox", host: "127.0.0.1", port: 4658,
    fingerprint: String(repeating: "ab", count: 32))

let link = PairLink(host: "127.0.0.1", port: 4658, code: "ABCD-EFGH", fingerprint: paired.fingerprint)

let address = PaneAddress(host: nil, session: "work", pane: 3, label: "work · 1 · cat")

/// A value behind a lock, for fakes read and written from several threads.
final class Locked<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value

    init(_ value: Value) {
        self.value = value
    }

    var get: Value {
        lock.withLock { value }
    }

    func set(_ new: Value) {
        lock.withLock { value = new }
    }

    func update(_ change: (inout Value) -> Void) {
        lock.withLock { change(&value) }
    }
}

final class FakeCore: Core, @unchecked Sendable {
    let parsed = Locked<Result<PairLink, PairLinkError>>(.success(link))
    let pairing = Locked<Result<Paired, ClientError>>(.success(paired))
    /// The device names `pair` was asked with.
    let pairedAs = Locked<[String]>([])
    let client = FakeClient()
    let stateWatch = FakeStateWatch()
    let paneWatch = FakePaneWatch()
    /// The sizes panes were watched at.
    let fits = Locked<[PaneFit?]>([])
    let talkFeed = FakeTalkFeed()
    let listener = FakeListener()
    /// The kinds and the event to come back after that each live connection was opened with.
    let listened = Locked<[([NoticeKind], UInt64?)]>([])

    func parsePairLink(_ text: String) throws -> PairLink {
        try parsed.get.get()
    }

    func pair(_ link: PairLink, deviceName: String) throws -> Paired {
        pairedAs.update { $0.append(deviceName) }
        return try pairing.get.get()
    }

    func client(_ paired: Paired) -> any ImkrClientProtocol {
        client
    }

    func watchState(_ paired: Paired) -> any StateWatchProtocol {
        stateWatch
    }

    func watchPane(_ paired: Paired, at address: PaneAddress, fit: PaneFit?) -> any PaneWatchProtocol {
        fits.update { $0.append(fit) }
        return paneWatch
    }

    func watchTalk(_ paired: Paired, at address: PaneAddress) -> any TalkFeed {
        talkFeed
    }

    func listen(_ paired: Paired, kinds: [NoticeKind], after: UInt64?) -> any ListenerProtocol {
        listened.update { $0.append((kinds, after)) }
        return listener
    }

    func dictationLimitSeconds() -> Int { 120 }
}

/// The live connection: what the test queues, one per `next`; stopped, `Stopped`.
final class FakeListener: ListenerProtocol, @unchecked Sendable {
    let feed = Feed<LiveEvent>()

    func give(_ event: LiveEvent) { feed.give(.success(event)) }

    func next() throws -> LiveEvent {
        guard let event = try feed.take() else { throw LiveError.Stopped }
        return event
    }

    func retryNow() {}
    func stop() { feed.stop() }
}

/// The phone's notifications: what was posted, and what the person answers.
final class FakeNotifications: Notifications, @unchecked Sendable {
    let now = Locked<NoticePermission>(.allowed)
    /// What the person answers the system's question with.
    let answer = Locked(true)
    let asked = Locked(0)
    let posted = Locked<[ShownNotice]>([])

    func permission() async -> NoticePermission { now.get }

    func ask() async -> Bool {
        asked.update { $0 += 1 }
        let yes = answer.get
        now.set(yes ? .allowed : .refused)
        return yes
    }

    func post(_ shown: ShownNotice) async {
        posted.update { $0.append(shown) }
    }
}

final class FakeStore: PairingStore, @unchecked Sendable {
    let stored = Locked<Paired?>(nil)
    /// What `load`, `save` and `forget` throw, if anything.
    let failure = Locked<KeychainError?>(nil)

    func load() throws -> Paired? {
        if let failure = failure.get { throw failure }
        return stored.get
    }

    func save(_ paired: Paired) throws {
        if let failure = failure.get { throw failure }
        stored.set(paired)
    }

    func forget() throws {
        if let failure = failure.get { throw failure }
        stored.set(nil)
    }
}

/// What a live watch gives: what the test queues, one per `take`, waiting
/// for more until it is stopped; then nil.
final class Feed<Update: Sendable>: @unchecked Sendable {
    private let condition = NSCondition()
    private var queued: [Result<Update, ClientError>] = []
    private var stopped = false

    var isStopped: Bool {
        condition.withLock { stopped }
    }

    func give(_ update: Result<Update, ClientError>) {
        condition.withLock {
            queued.append(update)
            condition.broadcast()
        }
    }

    func take() throws -> Update? {
        condition.lock()
        defer { condition.unlock() }
        while queued.isEmpty && !stopped {
            condition.wait()
        }
        if stopped {
            return nil
        }
        return try queued.removeFirst().get()
    }

    func stop() {
        condition.withLock {
            stopped = true
            condition.broadcast()
        }
    }
}

final class FakeStateWatch: StateWatchProtocol, @unchecked Sendable {
    let feed = Feed<MachineState>()

    func next() throws -> MachineState? { try feed.take() }
    func current() -> MachineState? { nil }
    func stop() { feed.stop() }
}

final class FakePaneWatch: PaneWatchProtocol, @unchecked Sendable {
    let feed = Feed<PaneUpdate>()

    func next() throws -> PaneUpdate? { try feed.take() }
    func stop() { feed.stop() }
}

/// A conversation: what the test queues, and what was said before.
final class FakeTalkFeed: TalkFeed, @unchecked Sendable {
    let feed = Feed<TalkUpdate>()
    /// The feeds that went on from this one.
    let went = Locked<[FakeTalkFeed]>([])
    let before = Locked<Result<Talk, ClientError>>(.failure(.TooOld))

    func next() throws -> TalkUpdate? { try feed.take() }
    func older() throws -> Talk { try before.get.get() }
    func stop() { feed.stop() }

    func goOn() -> any TalkFeed {
        let next = FakeTalkFeed()
        went.update { $0.append(next) }
        return next
    }
}

/// A client that records what was typed; what the tests do not use, an
/// older imkr would not know either.
final class FakeClient: ImkrClientProtocol, @unchecked Sendable {
    struct Sent: Equatable {
        let session: String
        let pane: UInt64
        let text: String
        let enter: Bool
    }

    let sent = Locked<[Sent]>([])
    let keysTyped = Locked<[PaneKey]>([])
    let released = Locked<[UInt64]>([])
    /// What `send` and `keys` throw, if anything.
    let failure = Locked<ClientError?>(nil)

    /// Holds each send until opened.
    let sendGate = Locked<Bool>(true)
    func send(host: String?, session: String, pane: UInt64, text: String, enter: Bool, noDialog: Bool) throws {
        while !sendGate.get { usleep(1000) }
        if let failure = failure.get { throw failure }
        sent.update { $0.append(Sent(session: session, pane: pane, text: text, enter: enter)) }
        calls.update { $0.append(enter ? text + "⏎" : text) }
        saidNoDialog.update { $0.append(noDialog) }
    }

    /// What each call typed, in its order: text as it is, keys by their names.
    let calls = Locked<[String]>([])
    /// Which of these calls said that no dialog is seen where it was typed.
    let saidNoDialog = Locked<[Bool]>([])
    func keys(host: String?, session: String, pane: UInt64, keys: [PaneKey], noDialog: Bool) throws {
        if let failure = failure.get { throw failure }
        keysTyped.update { $0.append(contentsOf: keys) }
        calls.update { $0.append(keys.map { "\($0)" }.joined(separator: "+")) }
        saidNoDialog.update { $0.append(noDialog) }
    }

    func release(host: String?, session: String, pane: UInt64) throws {
        released.update { $0.append(pane) }
    }

    /// The answers the board was given: question and text.
    let answered = Locked<[(UInt32, String)]>([])
    /// What `questions` and `answerQuestion` give.
    let boardRead = Locked<Result<SessionBoard, ClientError>>(.failure(.TooOld))
    /// How often the board was read.
    let boardReads = Locked(0)
    let answering = Locked<Result<Void, ClientError>>(.success(()))
    /// The folders asked for, by machine and folder, and what each listing gives.
    let foldersAsked = Locked<[String]>([])
    let folderList = Locked<Result<[String], ClientError>>(.failure(.TooOld))
    /// The sessions asked to start, and what starting gives.
    let startsAsked = Locked<[NewSession]>([])
    let starting = Locked<Result<StartedSession, ClientError>>(.failure(.TooOld))
    /// Holds a start's answer back until it is signalled.
    let startGate = Locked<DispatchSemaphore?>(nil)
    /// The marks asked for: session and on.
    let laters = Locked<[(String, Bool)]>([])
    let laterResult = Locked<Result<Void, ClientError>>(.failure(.TooOld))
    /// The sessions asked to close.
    let shuts = Locked<[String]>([])
    let shutResult = Locked<Result<Void, ClientError>>(.failure(.TooOld))
    /// How often the state was asked for, and what it gives.
    let stateAsked = Locked(0)
    let stateRead = Locked<Result<MachineState, ClientError>>(.failure(.TooOld))

    func answerQuestion(host: String?, session: String, id: UInt32, text: String) throws {
        answered.update { $0.append((id, text)) }
        try answering.get.get()
    }
    /// Whether the machine dictates, what dictating gives, and the recordings sent: their bytes and rate.
    let dictationOffered = Locked<Result<Bool, ClientError>>(.failure(.TooOld))
    let dictating = Locked<Result<String, ClientError>>(.failure(.TooOld))
    let dictated = Locked<[(Int, UInt32)]>([])
    func dictate(pcm: Data, sampleRate: UInt32) throws -> String {
        dictated.update { $0.append((pcm.count, sampleRate)) }
        return try dictating.get.get()
    }
    func dictation() throws -> Bool { try dictationOffered.get.get() }
    func folders(host: String?, dir: String) throws -> [String] {
        foldersAsked.update { $0.append("\(host ?? "-"):\(dir)") }
        return try folderList.get.get()
    }
    /// The notepad as the machine keeps it, the edits asked for, and what the next call throws instead.
    let notes = Locked<[PaneNote]>([])
    let notepadEdits = Locked<[NotepadEdit?]>([])
    let notepadFailure = Locked<ClientError?>(nil)
    func notepad(host: String?, session: String, pane: UInt64, edit: NotepadEdit?) throws -> [PaneNote] {
        notepadEdits.update { $0.append(edit) }
        if let failure = notepadFailure.get {
            notepadFailure.set(nil)
            throw failure
        }
        // As the machine does: a note is named by its place and its text.
        func named(_ index: UInt32, _ text: String) throws -> Int {
            let i = Int(index)
            guard notes.get.indices.contains(i), notes.get[i].text == text else {
                throw ClientError.Server(status: 409, detail: "the notepad changed: note \(i) is not \(text)")
            }
            return i
        }
        switch edit {
        case nil: break
        case .add(let text): notes.update { $0.append(PaneNote(text: text, sent: false)) }
        case .send(let index, let text):
            let i = try named(index, text)
            notes.update { $0[i] = PaneNote(text: text, sent: true) }
        case .remove(let index, let text):
            let i = try named(index, text)
            notes.update { _ = $0.remove(at: i) }
        }
        return notes.get
    }
    func questions(host: String?, session: String) throws -> SessionBoard {
        boardReads.update { $0 += 1 }
        return try boardRead.get.get()
    }
    /// What the keeper's answers give, and the replies sent to them.
    let answersRead = Locked<Result<[KeeperAnswer], ClientError>>(.success([]))
    let replies = Locked<[(String, UInt32, String)]>([])
    let replying = Locked<Result<Void, ClientError>>(.success(()))
    func answers(host: String?, session: String) throws -> [KeeperAnswer] {
        try answersRead.get.get()
    }
    func reply(host: String?, session: String, id: UInt32, text: String) throws {
        replies.update { $0.append((session, id, text)) }
        try replying.get.get()
    }
    /// The sizes the pane was read at, and what reading gives.
    let readsAt = Locked<[PaneFit?]>([])
    let reading = Locked<Result<PaneScreen, ClientError>>(.failure(.TooOld))
    func read(host: String?, session: String, pane: UInt64, fit: PaneFit?) throws -> PaneScreen {
        readsAt.update { $0.append(fit) }
        return try reading.get.get()
    }
    /// The wheel's turns asked for, and whether the program takes them.
    let scrolled = Locked<[Int32]>([])
    let scrolling = Locked<Result<Bool, ClientError>>(.failure(.TooOld))
    /// Holds each turn until opened: turns asked for meanwhile wait.
    let scrollGate = Locked<Bool>(true)
    func scroll(host: String?, session: String, pane: UInt64, lines: Int32) throws -> Bool {
        while !scrollGate.get { usleep(1000) }
        scrolled.update { $0.append(lines) }
        return try scrolling.get.get()
    }
    func setLater(host: String?, session: String, on: Bool) throws {
        laters.update { $0.append((session, on)) }
        try laterResult.get.get()
    }
    /// The rows and steps asked for whole, and what the next one gives.
    let entriesAsked = Locked<[UInt64]>([])
    let entry = Locked<Result<TalkWhole, ClientError>>(.failure(.TooOld))
    func talkEntry(host: String?, session: String, pane: UInt64, order: UInt64) throws -> TalkWhole {
        entriesAsked.update { $0.append(order) }
        return try entry.get.get()
    }
    func setPush(target: PushTarget?, kinds: [NoticeKind]) throws -> [NoticeKind] { throw ClientError.TooOld }
    /// What was asked to close, of which session.
    let shutTargets = Locked<[CloseTarget]>([])
    func shut(host: String?, session: String, what: CloseTarget) throws {
        shuts.update { $0.append(session) }
        shutTargets.update { $0.append(what) }
        try shutResult.get.get()
    }
    /// The splits asked for, by pane and how, and what splitting gives.
    let splits = Locked<[(UInt64, PaneSplit)]>([])
    let splitting = Locked<Result<NewPane, ClientError>>(.failure(.TooOld))
    func split(host: String?, session: String, pane: UInt64, how: PaneSplit) throws -> NewPane {
        splits.update { $0.append((pane, how)) }
        return try splitting.get.get()
    }
    func startSession(asked: NewSession) throws -> StartedSession {
        startsAsked.update { $0.append(asked) }
        startGate.get?.wait()
        return try starting.get.get()
    }
    func state() throws -> MachineState {
        stateAsked.update { $0 += 1 }
        return try stateRead.get.get()
    }
}

/// Waits until `done` holds, at most `seconds`: the models update on the
/// main actor after a call on another thread returned.
@MainActor
func eventually(_ seconds: Double = 5, _ done: () -> Bool) async -> Bool {
    let end = Date.now.addingTimeInterval(seconds)
    while !done() {
        if Date.now > end { return false }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return true
}

func machineState(sessions: [String]) -> MachineState {
    MachineState(
        machine: "proofbox", version: "0.21.198", device: "iPhone",
        machines: [
            Machine(
                host: nil, name: "proofbox", problem: nil,
                sessions: sessions.map { name in
                    Session(
                        host: nil, name: name, dormant: nil, keeper: false, later: nil, questions: 0, depth: 0,
                        elsewhere: nil, by: nil, dots: [],
                        panes: [
                            Pane(
                                id: 3, program: "cat", window: 1, dir: "work", agent: nil, since: 0, title: "",
                                rect: nil, notes: 0)
                        ])
                }, closed: [])
        ])
}

func paneScreen(_ text: String, spans: [PaneSpan] = []) -> PaneScreen {
    PaneScreen(text: text, spans: spans, cursor: nil, screenTop: nil, cells: [])
}

/// "Phone size" kept in memory, as the defaults keep it across launches.
final class FakePhoneSizeStore: PhoneSizeStore, @unchecked Sendable {
    let stored = Locked(true)

    func load() -> Bool { stored.get }
    func save(_ on: Bool) { stored.set(on) }
}

/// The panes that show their conversation, kept in memory.
final class FakeTalkChoice: TalkChoice, @unchecked Sendable {
    let stored = Locked<[PaneAddress]>([])

    func load(_ address: PaneAddress) -> Bool { stored.get.contains(address) }
    func save(_ address: PaneAddress, _ talk: Bool) {
        stored.update { stored in
            stored.removeAll { $0 == address }
            if talk { stored.append(address) }
        }
    }
    func forgetAll() { stored.set([]) }
}

/// A machine state with `sessions` on the paired machine.
func machineState(_ sessions: [Session]) -> MachineState {
    MachineState(
        machine: "proofbox", version: "0.21.205", device: "iPhone",
        machines: [Machine(host: nil, name: "proofbox", problem: nil, sessions: sessions, closed: [])])
}

/// Folds kept in memory, as the defaults keep them across launches.
final class FakeFoldStore: FoldStore, @unchecked Sendable {
    let stored = Locked<[String: Bool]>([:])

    let filter = Locked(ListFilter())

    func load() -> [String: Bool] { stored.get }
    func save(_ key: String, open: Bool) { stored.update { $0[key] = open } }
    func loadFilter() -> ListFilter { filter.get }
    func saveFilter(_ filter: ListFilter) { self.filter.set(filter) }
}

/// A microphone that records while held, and gives what it is told to have heard.
final class TestMicrophone: Microphone, @unchecked Sendable {
    /// What it heard, given when the recording ends (cut at the limit), and what it throws instead.
    let heard = Locked(Data(count: Recording.bytesPerSecond))
    let failure = Locked<MicrophoneError?>(nil)
    /// It records now.
    let recording = Locked(false)
    /// The limits it was asked to record within.
    let limits = Locked<[Int]>([])

    func record(limitBytes: Int, keepGoing: @escaping @Sendable () -> Bool) async throws -> Data {
        limits.update { $0.append(limitBytes) }
        if let failure = failure.get { throw failure }
        recording.set(true)
        defer { recording.set(false) }
        // Full at the limit, as the phone's stops there.
        while keepGoing() && heard.get.count < limitBytes && !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(2))
        }
        return heard.get.prefix(limitBytes)
    }
}

/// The screen switch and the background seconds, as dictation asked for them.
@MainActor
final class FakeAwake: Awake {
    /// Each switch of the screen, in order: true kept on, false free to lock again.
    private(set) var screen: [Bool] = []
    /// Background seconds asked for and not given back yet.
    private(set) var finishing = 0
    /// How often seconds were asked for.
    private(set) var asked = 0

    func keepScreenOn(_ on: Bool) { screen.append(on) }
    func beginFinishing() {
        finishing += 1
        asked += 1
    }
    func endFinishing() { finishing -= 1 }
}

/// Drafts kept in memory, as the caches keep them across an ended app.
final class FakeDraftStore: DraftStore, @unchecked Sendable {
    let stored = Locked<[String: String]>([:])

    func load(_ key: String) -> String { stored.get[key] ?? "" }
    func save(_ key: String, _ draft: String) { stored.update { $0[key] = draft.isEmpty ? nil : draft } }
    func forgetAll() { stored.set([:]) }
}
