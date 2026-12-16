import ImkrCore

// What the session list says, where the words depend on the values (Android:
// the plurals in res/values/strings.xml).

/// The "Needs me" chip as a screen reader says it, with how many sessions wait.
func needsMeSaid(_ count: Int) -> String {
    count == 1
        ? String(localized: "Needs me: show only what waits for you, 1 session")
        : String(localized: "Needs me: show only what waits for you, \(String(count)) sessions")
}

/// The question before `session` is closed: every program in it ends, and
/// an agent that runs there is named.
func closeSaid(_ session: Session) -> String {
    let agents = session.panes.filter { $0.agent != nil }.map(\.program)
    switch agents.count {
    case 0: return String(localized: "Every program in it ends.")
    case 1: return String(localized: "Every program in it ends, the agent \(agents[0]) too.")
    default: return String(localized: "Every program in it ends, the agents \(agents.joined(separator: ", ")) too.")
    }
}

/// The long press's first entry: marks the session, or takes its mark off.
func laterSaid(_ session: Session) -> String {
    session.later == nil ? String(localized: "Later at the computer") : String(localized: "Not later any more")
}
