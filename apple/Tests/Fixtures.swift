import ImkrCore

@testable import Imkr

// The Android app's fake sessions (app/src/test/.../Fakes.kt `STATE`,
// SymbolsScreenshotTest.kt), the same values: the tests of the tree and the
// snapshots draw what Android's tests and screenshots draw.

/// A pane of a fake session, running no agent.
func pane(_ id: Int, _ program: String, _ window: Int, _ dir: String) -> Pane {
    Pane(
        id: UInt64(id), program: program, window: UInt8(window), dir: dir, agent: nil, since: 0, title: "", rect: nil,
        notes: 0)
}

extension Pane {
    /// This pane, its agent `state` for `since` seconds, its title `title`.
    func doing(_ state: AgentState, _ since: Int, _ title: String = "") -> Pane {
        Pane(
            id: id, program: program, window: window, dir: dir, agent: state, since: UInt64(since), title: title,
            rect: rect, notes: notes)
    }
}

/// A fake session at the top of its machine, its dots from its agents in the core's order.
func session(_ name: String, _ panes: Pane...) -> Session { session(name, panes) }

/// The same, its panes as an array.
func session(_ name: String, _ panes: [Pane]) -> Session {
    let dots = panes.compactMap { pane in pane.agent.map { AgentDot(state: $0, window: pane.window) } }
        .sorted { (rank($0.state), $0.window) < (rank($1.state), $1.window) }
    return Session(
        host: nil, name: name, dormant: nil, keeper: false, later: nil, questions: 0, depth: 0, elsewhere: nil,
        by: nil, dots: dots, panes: panes)
}

extension Session {
    /// The core's records are constants in Swift: a changed copy.
    func with(
        keeper: Bool? = nil, depth: UInt8? = nil, questions: UInt32? = nil, by: String? = nil, host: String? = nil,
        dormant: String? = nil, panes: [Pane]? = nil, dots: [AgentDot]? = nil
    ) -> Session {
        Session(
            host: host ?? self.host, name: name, dormant: dormant ?? self.dormant, keeper: keeper ?? self.keeper,
            later: later, questions: questions ?? self.questions, depth: depth ?? self.depth, elsewhere: elsewhere,
            by: by ?? self.by, dots: dots ?? self.dots, panes: panes ?? self.panes)
    }
}

extension Machine {
    /// A changed copy: another name and address, a problem, other sessions.
    func with(
        host: String? = nil, name: String? = nil, problem: String? = nil, sessions: [Session]? = nil,
        closed: [Session]? = nil
    ) -> Machine {
        Machine(
            host: host ?? self.host, name: name ?? self.name, problem: problem ?? self.problem,
            sessions: sessions ?? self.sessions, closed: closed ?? self.closed)
    }
}

extension PaneScreen {
    /// A changed copy: other cells, another cursor (`.some(nil)`: none).
    func with(cells: [PaneCells]? = nil, cursor: PaneCursor?? = nil) -> PaneScreen {
        PaneScreen(
            text: text, spans: spans, cursor: cursor ?? self.cursor, screenTop: screenTop, cells: cells ?? self.cells)
    }
}

/// Another machine without sessions, that answered or said `problem`.
func emptyMachine(_ name: String, problem: String? = nil) -> Machine {
    Machine(host: name, name: name, problem: problem, sessions: [], closed: [])
}

/// The closed and stopped sessions of the fake state.
private let closedNames = ["apple-shell", "brain-sync", "docs-build", "old-review", "web-port"]

/// The paired machine with a keeper, a bee under it, that bee's own bee and
/// five closed sessions; another machine with an agent done and one failed;
/// one that is off; one with no sessions (Android `STATE`).
let fixtureState = MachineState(
    machine: "codingmachine", version: "0.21.153", device: nil,
    machines: [
        Machine(
            host: nil, name: "codingmachine", problem: nil,
            sessions: [
                session(
                    "imkr", pane(0, "claude", 1, "imkr").doing(.working, 75, "Orchestrating the bees"),
                    pane(1, "zsh", 2, "imkr")
                ).with(keeper: true, questions: 1),
                session(
                    "android4-design",
                    pane(0, "claude", 1, "android4-design").doing(.blocked, 125, "Reviewing the diff"),
                    pane(2, "zsh", 2, "android4-design")
                ).with(depth: 1),
                session("android4-review", pane(0, "codex", 1, "android4-review").doing(.idle, 3_700)).with(depth: 2),
            ],
            closed: closedNames.enumerated().map { i, name in
                session(name).with(dormant: i % 2 == 0 ? "closed" : "stopped")
            }),
        Machine(
            host: "laptop", name: "laptop", problem: nil,
            sessions: [
                session("site", pane(4, "claude", 2, "site").doing(.done, 30, "Ship the landing page"))
                    .with(host: "laptop"),
                session("notes", pane(5, "codex", 3, "notes").doing(.failed, 9))
                    .with(by: "by desktop:imker/0", host: "laptop"),
            ],
            closed: []),
        emptyMachine("desktop", problem: "offline"),
        emptyMachine("kiserver"),
    ])

/// Android's SymbolsScreenshotTest `symbols_cases`: five keepers at work, their
/// bees all done, one at work, one waiting, one failed, all in the background;
/// the bees shut to one row each.
let symbolsCases: (state: MachineState, folds: [String: Bool]) = {
    var ids = 0
    func one(_ name: String, _ state: AgentState) -> Session {
        defer { ids += 1 }
        return session(name, pane(ids, "claude", 1, name).doing(state, 60))
    }
    func keeper(_ name: String, _ states: AgentState...) -> [Session] {
        [one(name, .working).with(keeper: true)]
            + states.enumerated().map { i, state in one("\(name)-\(i + 1)", state).with(depth: 1) }
    }
    let sessions =
        keeper("all-done", .done, .done) + keeper("one-works", .done, .working, .done)
        + keeper("one-waits", .working, .blocked, .done) + keeper("one-failed", .working, .failed)
        + keeper("background", .background, .background)
    let state = MachineState(
        machine: fixtureState.machine, version: fixtureState.version, device: fixtureState.device,
        machines: [Machine(host: nil, name: "codingmachine", problem: nil, sessions: sessions, closed: [])])
    let folds = Dictionary(
        uniqueKeysWithValues: sessions.filter { $0.depth > 0 }.map { (Folds.session($0).key, false) })
    return (state, folds)
}()

/// `fixtureState` with three sessions that wait: the keeper imkr asks,
/// android4-design is blocked, and on laptop "review" is blocked in its
/// second window (Android `WAITING_STATE`).
let waitingState: MachineState = {
    let review = session(
        "review", pane(6, "zsh", 1, "review"), pane(7, "claude", 2, "review").doing(.blocked, 40, "Allow the push?")
    ).with(host: "laptop")
    return fixtureState.with(
        machines: fixtureState.machines.map { machine in
            machine.name == "laptop" ? machine.with(sessions: machine.sessions + [review]) : machine
        })
}()

/// `fixtureState` with nothing that waits: the keeper's question answered, the
/// blocked agent idle (Android `NOTHING_WAITS`).
let nothingWaits = fixtureState.with(
    machines: fixtureState.machines.map { machine in
        machine.with(
            sessions: machine.sessions.map { session in
                session.with(
                    questions: 0,
                    panes: session.panes.map { $0.agent == .blocked ? $0.doing(.idle, Int($0.since), $0.title) : $0 },
                    dots: session.dots.map { $0.state == .blocked ? AgentDot(state: .idle, window: $0.window) : $0 })
            })
    })

/// A question long enough that one row never holds it (Android questions/Board.kt).
let longQuestion =
    "Should the bee delete the old branch kunden-x before the release, or keep it until Volker "
    + "has checked the invoices?\nIf it stays, the release notes have to say why."

/// An open question with a recommendation, as the machine lists it.
let openQuestion = BoardQuestion(
    id: 3, text: longQuestion, from: "bee api-fix", recommend: "Keep it until Friday.", refs: [1], open: true,
    answer: nil, answeredBy: nil, askedAt: 1_765_432_100, answeredAt: nil)

/// A question answered on a phone.
let answeredQuestion = BoardQuestion(
    id: 1, text: "May the bee push?", from: "bee api-fix", recommend: nil, refs: [], open: false,
    answer: "Yes, push.", answeredBy: "Pixel", askedAt: 1_765_432_100, answeredAt: 1_765_432_200)

let keeperReply = KeeperAnswer(
    id: 2, question: "Is the release out?", text: "Not yet: the tests run.", blocks: [], at: 1_765_432_300)

let board = SessionBoard(open: [openQuestion], answered: [answeredQuestion], answers: [keeperReply])
