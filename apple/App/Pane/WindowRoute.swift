import ImkrCore

/// A session's window view: its panes, and the one shown first.
struct WindowRoute: Hashable, Sendable {
    let panes: [PaneAddress]
    let selected: UInt64

    init(session: Session, selected: UInt64) {
        panes = session.panes.map { pane in
            PaneAddress(
                host: session.host, session: session.name, pane: pane.id,
                label: "\(session.name) · \(pane.window) · \(pane.program)")
        }
        self.selected = selected
    }
}
