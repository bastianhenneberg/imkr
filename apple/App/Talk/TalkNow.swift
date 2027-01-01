import ImkrCore
import SwiftUI

/// Below the last row: what the agent waits for, or that it works (Android:
/// Now in talk/TalkPane.kt).
struct TalkNow: View {
    let talk: Talk
    let onTerminal: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let asks = talk.asks {
                AskCard(asks: asks, onTerminal: onTerminal)
            } else if talk.state == .blocked {
                // Only its terminal shows for what: nothing is told that may not be what it asks.
                WaitsCard(title: String(localized: "It waits for you"), onTerminal: onTerminal) {
                    Text("What it asks stands in the terminal.")
                }
            } else if let state = talk.state, let word = doing(state) {
                let look = Glyphs.look(state)
                Text(verbatim: "\(look.glyph) \(word)")
                    .font(.subheadline)
                    .foregroundStyle(look.color.color)
            } else if talk.rows.isEmpty {
                Text("Nothing was said yet.").foregroundStyle(Honey.muted.color)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 8, alignment: .leading)
        .padding(.bottom, 8)
    }

    /// What an agent at work, or that failed, is called; nil when its words say it all.
    private func doing(_ state: AgentState) -> String? {
        switch state {
        case .working: String(localized: "working")
        case .background: String(localized: "waiting for a job")
        case .failed: String(localized: "failed")
        case .blocked, .idle, .done: nil
        }
    }
}
