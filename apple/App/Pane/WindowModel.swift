import ImkrCore
import Observation

/// The machine's sessions while a pane is on screen: the windows and the
/// layout of the pane's session, for the tabs and the layout over the pane,
/// and the other sessions that wait for the person. Known at once from what
/// the session list saw last (`seen`), then watched live; a failed look keeps
/// what was known (the pane's own reading says what is wrong). It splits and
/// closes from the pane screen, and asks again at once after each (Android:
/// pane/WindowsViewModel.kt).
@MainActor
@Observable
final class WindowModel {
    private(set) var state: MachineState?
    /// A split or a close on its way.
    private(set) var changing = false
    /// Why the last split or close failed.
    private(set) var changeProblem: String?
    /// What the last split or close came to, until the screen followed it.
    private(set) var done: Changed?

    @ObservationIgnored private let core: any Core
    @ObservationIgnored private let paired: Paired
    @ObservationIgnored private let client: any ImkrClientProtocol

    init(core: any Core, paired: Paired, seen: MachineState?) {
        self.core = core
        self.paired = paired
        client = core.client(paired)
        state = seen
    }

    /// The session `address` belongs to, once known.
    func session(_ address: PaneAddress) -> Session? {
        state?.machines.lazy.flatMap(\.sessions).first { $0.host == address.host && $0.name == address.session }
    }

    /// The other sessions that wait for the person, the next one to go to first (`waitingAfter`).
    func waiting(_ address: PaneAddress) -> [Session] {
        state.map { waitingAfter($0, host: address.host, name: address.session) } ?? []
    }

    /// Watches the sessions until the calling task is cancelled; a failure keeps what was known.
    func watch(retryAfter: Double = 5) async {
        let watch = core.watchState(paired)
        let updates = Blocking.updates(retryAfter: retryAfter, next: { try watch.next() }, stop: { watch.stop() })
        for await update in updates {
            if case .success(let state) = update { self.state = state }
        }
    }

    /// A shell beside or below the pane at `address`, or in a new window; `done` says which pane it is.
    func split(_ address: PaneAddress, how: PaneSplit) async {
        await changing(address) { client in
            let new = try client.split(host: address.host, session: address.session, pane: address.pane, how: how)
            return .split(pane: new.pane)
        }
    }

    /// Closes `what` while the pane at `address` is on screen; `done` says
    /// which pane to show instead, none once the session is closed (or
    /// nothing is left).
    func shut(_ what: CloseTarget, shown address: PaneAddress) async {
        let panes = session(address)?.panes ?? []
        let gone: (Pane) -> Bool =
            switch what {
            case .pane(let pane): { $0.id == pane }
            case .window(let window): { $0.window == window }
            case .session: { _ in true }
            }
        let window = panes.first { $0.id == address.pane }?.window
        let left = panes.filter { !gone($0) }
        // The pane on screen if it stays, else another of its window, else any.
        let next = left.first { $0.id == address.pane } ?? left.first { $0.window == window } ?? left.first
        await changing(address) { client in
            try client.shut(host: address.host, session: address.session, what: what)
            return .shut(next: next)
        }
    }

    /// The screen followed what `done` came to.
    func followed() {
        done = nil
    }

    private func changing(
        _ address: PaneAddress, _ call: @escaping @Sendable (any ImkrClientProtocol) throws -> Changed
    ) async {
        guard !changing else { return }
        changing = true
        changeProblem = nil
        let answer: Result<Changed, any Error>
        do {
            answer = .success(try await Blocking.run { [client] in try call(client) })
        } catch {
            answer = .failure(error)
        }
        // The tabs and the session list show it at once.
        if let state = try? await Blocking.run({ [client] in try client.state() }) { self.state = state }
        changing = false
        switch answer {
        case .success(let changed): done = changed
        case .failure(let error): changeProblem = problemText(error)
        }
    }
}

/// What a split or close from the pane screen came to, for the screen to follow.
enum Changed: Equatable, Sendable {
    /// A new pane, to show.
    case split(pane: UInt64)
    /// Closed: `next` to show instead, nil back to the sessions.
    case shut(next: Pane?)
}

/// What closing `asked` in `session` closes: the session itself when it is its
/// last pane or last window, which the machine would refuse to close alone.
func closing(_ session: Session, _ asked: CloseTarget) -> CloseTarget {
    let last =
        switch asked {
        case .pane: session.panes.count <= 1
        case .window: Set(session.panes.map(\.window)).count <= 1
        case .session: true
        }
    return last ? .session : asked
}

/// What the dialog before closing `target` of `session` says: its title, what
/// ends (a pane's program, the agents in a window or the session), and its
/// button. The last pane or window is offered as closing the session, by its
/// name (Android: CloseDialog in pane/PaneMenu.kt).
struct CloseWords: Equatable {
    let title: String
    let message: String
    let confirm: String

    init(_ session: Session, _ target: CloseTarget) {
        let panes: [Pane] =
            switch target {
            case .pane(let pane): session.panes.filter { $0.id == pane }
            case .window(let window): session.panes.filter { $0.window == window }
            case .session: session.panes
            }
        let agents = panes.filter { $0.agent != nil }.map(\.program).joined(separator: ", ")
        switch target {
        case .pane:
            title = String(localized: "Close the pane of \(panes.first?.program ?? "")?")
        case .window(let window):
            title = String(localized: "Close window \(String(window))?")
        case .session:
            title = String(localized: "Close session \(session.name)?")
        }
        let ends =
            if !agents.isEmpty {
                String(localized: "What runs there ends, agents included: \(agents).")
            } else if target == .session {
                String(localized: "Every program in it ends.")
            } else {
                String(localized: "What runs there ends.")
            }
        let last = target == .session
        message = last ? String(localized: "It is the session's last: closing it closes the session. \(ends)") : ends
        confirm = last ? String(localized: "Close session") : String(localized: "Close")
    }
}
