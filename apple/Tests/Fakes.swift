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

    func send(host: String?, session: String, pane: UInt64, text: String, enter: Bool) throws {
        if let failure = failure.get { throw failure }
        sent.update { $0.append(Sent(session: session, pane: pane, text: text, enter: enter)) }
    }

    func keys(host: String?, session: String, pane: UInt64, keys: [PaneKey]) throws {
        if let failure = failure.get { throw failure }
        keysTyped.update { $0.append(contentsOf: keys) }
    }

    func release(host: String?, session: String, pane: UInt64) throws {
        released.update { $0.append(pane) }
    }

    func answerQuestion(host: String?, session: String, id: UInt32, text: String) throws { throw ClientError.TooOld }
    func dictate(pcm: Data, sampleRate: UInt32) throws -> String { throw ClientError.TooOld }
    func dictation() throws -> Bool { throw ClientError.TooOld }
    func folders(host: String?, dir: String) throws -> [String] { throw ClientError.TooOld }
    func notepad(host: String?, session: String, pane: UInt64, edit: NotepadEdit?) throws -> [PaneNote] {
        throw ClientError.TooOld
    }
    func questions(host: String?, session: String) throws -> SessionBoard { throw ClientError.TooOld }
    func read(host: String?, session: String, pane: UInt64, fit: PaneFit?) throws -> PaneScreen {
        throw ClientError.TooOld
    }
    func scroll(host: String?, session: String, pane: UInt64, lines: Int32) throws -> Bool { throw ClientError.TooOld }
    func setLater(host: String?, session: String, on: Bool) throws { throw ClientError.TooOld }
    func setPush(target: PushTarget?, kinds: [NoticeKind]) throws -> [NoticeKind] { throw ClientError.TooOld }
    func shut(host: String?, session: String, what: CloseTarget) throws { throw ClientError.TooOld }
    func split(host: String?, session: String, pane: UInt64, how: PaneSplit) throws -> NewPane {
        throw ClientError.TooOld
    }
    func startSession(asked: NewSession) throws -> StartedSession { throw ClientError.TooOld }
    func state() throws -> MachineState { throw ClientError.TooOld }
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

/// Folds kept in memory, as the defaults keep them across launches.
final class FakeFoldStore: FoldStore, @unchecked Sendable {
    let stored = Locked<[String: Bool]>([:])

    func load() -> [String: Bool] { stored.get }
    func save(_ key: String, open: Bool) { stored.update { $0[key] = open } }
}
