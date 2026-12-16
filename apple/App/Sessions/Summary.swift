import ImkrCore

// What goes on under a row of the session list, as the Android app sums it
// up (android/.../sessions/Summary.kt, Age.kt).

/// How the sessions under a row are, in one mark: the state of the most
/// urgent of them and how many are in it (src/sidebar.rs `hive_state`).
struct Hive: Hashable, Sendable {
    let state: AgentState
    let count: Int
}

/// What goes on under a row: its mark, and shut, the open questions under it
/// and how many agents are in each state.
struct Summary: Hashable, Sendable {
    var questions = 0
    var agents: [AgentState: Int] = [:]
    var hive: Hive?

    static let none = Summary()

    /// Nothing to show: no question, no session under it.
    var isEmpty: Bool { questions == 0 && hive == nil }
}

/// The mark of `sessions`: the most urgent state among them and how many are
/// in it. One waiting for a job in the background counts as working; the mark
/// is `.background` (dim) only when every working one waits so. Nil without sessions.
func hiveOf(_ sessions: [Session]) -> Hive? {
    let states = sessions.map(stateOf)
    guard let top = states.map(counted).min(by: { rank($0) < rank($1) }) else { return nil }
    let those = states.filter { counted($0) == top }
    let dim = top == .working && those.allSatisfy { $0 == .background }
    return Hive(state: dim ? .background : top, count: those.count)
}

/// The sessions under an open row: its mark alone, they show under it.
func openSummary(_ sessions: [Session]) -> Summary {
    Summary(hive: hiveOf(sessions))
}

/// What goes on in the `sessions` under a shut row: its mark, their questions,
/// and their agents by state.
func shutSummary(_ sessions: [Session]) -> Summary {
    var agents: [AgentState: Int] = [:]
    for state in sessions.flatMap({ $0.panes.compactMap(\.agent) }) where state != .idle {
        agents[counted(state), default: 0] += 1
    }
    return Summary(questions: sessions.reduce(0) { $0 + Int($1.questions) }, agents: agents, hive: hiveOf(sessions))
}

private func counted(_ state: AgentState) -> AgentState {
    state == .background ? .working : state
}

/// How long a state has lasted, as the sidebar shows it (src/sidebar.rs `age`).
func age(_ seconds: UInt64) -> String {
    switch seconds {
    case ..<60: "\(seconds)s"
    case ..<3600: "\(seconds / 60)m"
    case ..<86_400: "\(seconds / 3600)h"
    default: "\(seconds / 86_400)d"
    }
}
