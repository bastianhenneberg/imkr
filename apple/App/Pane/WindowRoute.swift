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
}

/// What a pane's bar says, as the Android app's does: "claude in work".
func paneLabel(program: String, session: String) -> String {
    String(localized: "\(program) in \(session)")
}
