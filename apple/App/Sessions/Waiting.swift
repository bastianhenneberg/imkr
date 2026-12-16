import ImkrCore

// Which sessions wait for the person, and the list's filter (Android:
// sessions/Waiting.kt, ListFilter in sessions/Folds.kt).

/// What the session list shows: only the sessions that wait for the person
/// (`needsMe`), and only one `machine`'s (by name; nil, all). Kept like the
/// folds: it is how the person reads the list, and the chips over it say so.
struct ListFilter: Hashable, Sendable {
    var needsMe = false
    var machine: String?
}

extension Session {
    /// Whether the session waits for the person, as the list marks it: its
    /// keeper asks (`?N`), or an agent in it is blocked (the red ◆).
    var waits: Bool {
        questions > 0 || panes.contains { $0.agent == .blocked }
    }
}

/// Every session of `state` that waits, in the list's order: machine by machine, each top down.
func waitingIn(_ state: MachineState) -> [Session] {
    state.machines.flatMap { $0.sessions.filter(\.waits) }
}

/// The sessions of `state` that wait for the person, in the list's order from
/// the one after the session `name` on `host`, round past the end to the top;
/// from the top when it is not in the list. The first is the next one to go to.
func waitingAfter(_ state: MachineState, host: String?, name: String) -> [Session] {
    let all = state.machines.flatMap(\.sessions)
    let here = all.firstIndex { $0.host == host && $0.name == name } ?? -1
    let round = all[(here + 1)...] + all[..<max(here, 0)]
    return round.filter(\.waits)
}

/// The pane to show of a waiting `session`: its first blocked agent's, else
/// its first agent's, else its first pane; nil for a session without panes.
func waitingPane(_ session: Session) -> Pane? {
    session.panes.first { $0.agent == .blocked } ?? session.panes.first { $0.agent != nil } ?? session.panes.first
}

/// The machine `filter` chooses, by its name: nil for all of them, also when
/// the chosen one is not in `state` any more.
func chosenMachine(_ state: MachineState, _ filter: ListFilter) -> String? {
    guard let name = filter.machine, state.machines.contains(where: { $0.name == name }) else { return nil }
    return name
}

/// `state` with only the machine `filter` chooses, or all of them (`chosenMachine`).
func onMachine(_ state: MachineState, _ filter: ListFilter) -> MachineState {
    guard let chosen = chosenMachine(state, filter) else { return state }
    return state.with(machines: state.machines.filter { $0.name == chosen })
}

/// `state` as `filter` leaves it: on its machine (`onMachine`), and with
/// "Needs me" only the sessions that wait and those above them in their tree
/// (a waiting bee keeps its keeper), on the machines that have one; nothing
/// stopped or closed.
func filtered(_ state: MachineState, _ filter: ListFilter) -> MachineState {
    let shown = onMachine(state, filter)
    guard filter.needsMe else { return shown }
    return shown.with(
        machines: shown.machines.compactMap { machine in
            let kept = keptWaiting(machine)
            return kept.isEmpty
                ? nil
                : Machine(host: machine.host, name: machine.name, problem: machine.problem, sessions: kept, closed: [])
        })
}

/// The windows of `session` where something waits, for "Needs me": those
/// with a blocked agent, else (a keeper that asks) the window the jump opens
/// (`waitingPane`); none for a session that is only above a waiting one.
func waitingWindows(_ session: Session) -> [Window] {
    let all = session.waits ? windowsOf(session) : []
    let blocked = all.filter { window in window.panes.contains { $0.agent == .blocked } }
    if !blocked.isEmpty { return blocked }
    let opened = waitingPane(session).map { Int($0.window) }
    return all.filter { $0.number == opened }
}

/// `machine`'s sessions that wait, and each one's sessions above it in the tree.
private func keptWaiting(_ machine: Machine) -> [Session] {
    let sessions = machine.sessions
    return sessions.enumerated().filter { i, session in
        // A session is above the ones that follow it while they are deeper.
        session.waits || sessions[(i + 1)...].prefix(while: { $0.depth > session.depth }).contains(where: \.waits)
    }.map(\.element)
}

extension MachineState {
    /// The core's records are constants in Swift: a copy with other machines.
    func with(machines: [Machine]) -> MachineState {
        MachineState(machine: machine, version: version, device: device, machines: machines)
    }
}
