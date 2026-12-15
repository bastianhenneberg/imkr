import ImkrCore
import SwiftUI

/// An agent's state as a coloured dot, named for VoiceOver.
struct AgentDotView: View {
    let state: AgentState

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 10, height: 10)
            .accessibilityLabel(name)
    }

    private var color: Color {
        switch state {
        case .blocked: .orange
        case .failed: .red
        case .working: .blue
        case .background: .teal
        case .done: .green
        case .idle: .gray
        }
    }

    private var name: String {
        switch state {
        case .blocked: String(localized: "waits for you")
        case .failed: String(localized: "failed")
        case .working: String(localized: "working")
        case .background: String(localized: "working in the background")
        case .done: String(localized: "done")
        case .idle: String(localized: "idle")
        }
    }
}
