import ImkrCore
import SwiftUI

/// A pane under its session: its window, its program and what it does.
struct PaneRow: View {
    let pane: Pane

    var body: some View {
        HStack(spacing: 8) {
            if let agent = pane.agent {
                AgentDotView(state: agent)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text("\(pane.window) · \(pane.program)")
                    .font(.subheadline.monospaced())
                if !pane.title.isEmpty {
                    Text(pane.title)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
        }
    }
}
