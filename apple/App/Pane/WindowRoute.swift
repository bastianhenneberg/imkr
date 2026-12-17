import ImkrCore

/// A session's window view: its panes, and the one shown first.
struct WindowRoute: Hashable, Sendable {
    let panes: [PaneAddress]
    let selected: UInt64

    init(session: Session, selected: UInt64) {
        panes = session.panes.map { pane in
            PaneAddress(
                host: session.host, session: session.name, pane: pane.id,
                label: paneLabel(program: pane.program, session: session.name))
        }
        self.selected = selected
    }

    /// The pane a tapped notification names, alone: the window's tabs come
    /// with the sessions, once watched.
    init(_ address: PaneAddress) {
        panes = [address]
        selected = address.pane
    }

    /// A session just started: its first pane, under what it runs (Android
    /// names it "Agent" or "Shell" until the list shows the program).
    init(started: StartedSession, program: String) {
        panes = [
            PaneAddress(
                host: started.host, session: started.session, pane: started.pane,
                label: paneLabel(program: program, session: started.session))
        ]
        selected = started.pane
    }
}

/// What a pane's bar says, as the Android app's does: "claude in work".
func paneLabel(program: String, session: String) -> String {
    String(localized: "\(program) in \(session)")
}
