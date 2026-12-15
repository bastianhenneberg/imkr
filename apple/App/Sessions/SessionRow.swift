import ImkrCore
import SwiftUI

/// A session's name with its marks, and a dot per agent.
struct SessionRow: View {
    let session: Session

    var body: some View {
        HStack(spacing: 6) {
            if session.keeper {
                Image(systemName: "flag.fill")
                    .foregroundStyle(.orange)
                    .accessibilityLabel("Keeper")
            }
            Text(session.name)
                .font(.headline)
            if session.questions > 0 {
                Text("?\(session.questions)")
                    .font(.caption.bold())
                    .foregroundStyle(.orange)
                    .accessibilityLabel("\(session.questions) open questions")
            }
            Spacer()
            ForEach(Array(session.dots.enumerated()), id: \.offset) { _, dot in
                AgentDotView(state: dot.state)
            }
        }
        .padding(.leading, Double(session.depth) * 12)
        .accessibilityElement(children: .combine)
    }
}
