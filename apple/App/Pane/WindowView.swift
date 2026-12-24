import ImkrCore
import SwiftUI

/// A session's panes, one at a time, live, with the session's windows over
/// them: the tabs, the layout and the bar's menu go to another pane of the
/// session, the waiting count to the next session that waits; each takes the
/// place of the pane on screen, so back leads to the list (Android:
/// PaneEntry in navigation/ImkrNavDisplay.kt).
struct WindowView: View {
    let app: AppModel
    /// Opens the answers of the session of the pane shown, a keeper's.
    let onAnswers: (PaneAddress) -> Void
    @State private var at: PaneAddress?
    @State private var windows: WindowModel?
    @Environment(\.dismiss) private var dismiss

    init(
        app: AppModel, route: WindowRoute, seen: MachineState? = nil,
        onAnswers: @escaping (PaneAddress) -> Void = { _ in }
    ) {
        self.app = app
        self.onAnswers = onAnswers
        _at = State(initialValue: route.panes.first { $0.pane == route.selected } ?? route.panes.first)
        if case .paired(let paired) = app.phase {
            _windows = State(initialValue: WindowModel(core: app.core, paired: paired, seen: seen))
        }
    }

    var body: some View {
        if case .paired(let paired) = app.phase, let at, let windows {
            PaneView(
                core: app.core, paired: paired, address: at,
                heading: PaneHeading(
                    label: at.label, session: windows.session(at), pane: at.pane, layout: app.paneLayout,
                    waiting: windows.waiting(at), changing: windows.changing, changeProblem: windows.changeProblem),
                moves: moves(windows, at),
                onUnpaired: { Task { await app.forget(reason: .revoked) } }
            )
            // A new pane is a new model: its own watch, its own screen.
            .id(at)
            .navigationTitle(at.label)
            .navigationBarTitleDisplayMode(.inline)
            .imkrBar()
            .task {
                await windows.watch()
            }
            .onChange(of: windows.done) { _, done in
                guard let done else { return }
                windows.followed()
                follow(done, from: at)
            }
        }
    }

    private func moves(_ windows: WindowModel, _ at: PaneAddress) -> PaneMoves {
        PaneMoves(
            switchTo: { pane in
                self.at = PaneAddress(
                    host: at.host, session: at.session, pane: pane.id,
                    label: paneLabel(program: pane.program, session: at.session))
            },
            nextWaiting: {
                guard let next = windows.waiting(at).first, let shown = waitingPane(next) else { return }
                self.at = PaneAddress(
                    host: next.host, session: next.name, pane: shown.id,
                    label: paneLabel(program: shown.program, session: next.name))
            },
            showLayout: { app.paneLayout = $0 },
            split: { how in Task { await windows.split(at, how: how) } },
            answers: { onAnswers(at) },
            shut: { what in Task { await windows.shut(what, shown: at) } }
        )
    }

    /// Follows what a split or close from the pane `from` came to: the new
    /// pane, the pane left in its place, or back to the sessions once nothing is left.
    private func follow(_ done: Changed, from: PaneAddress) {
        let next: (UInt64, String)? =
            switch done {
            case .split(let pane): (pane, String(localized: "Shell"))
            case .shut(let pane): pane.map { ($0.id, $0.program) }
            }
        guard let next else {
            dismiss()
            return
        }
        if next.0 != from.pane {
            at = PaneAddress(
                host: from.host, session: from.session, pane: next.0,
                label: paneLabel(program: next.1, session: from.session))
        }
    }
}
