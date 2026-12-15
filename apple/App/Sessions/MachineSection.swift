import ImkrCore
import SwiftUI

/// One machine of the list: its running sessions, and why they are unknown
/// when it did not answer.
struct MachineSection: View {
    let machine: Machine

    var body: some View {
        Section {
            if let problem = machine.problem {
                Text(problem)
                    .foregroundStyle(.secondary)
            }
            ForEach(machine.sessions, id: \.key) { session in
                SessionRow(session: session)
                ForEach(session.panes, id: \.id) { pane in
                    NavigationLink(value: WindowRoute(session: session, selected: pane.id)) {
                        PaneRow(pane: pane)
                    }
                    .accessibilityIdentifier("pane.\(session.name).\(pane.program).\(pane.id)")
                }
            }
        } header: {
            Text(machine.name)
        }
    }
}
