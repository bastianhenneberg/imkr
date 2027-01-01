import ImkrCore
import SwiftUI

/// Above the first row: what was said before comes as soon as this is in
/// sight (Android: Before in talk/TalkPane.kt).
struct TalkBefore: View {
    let talk: Talk
    let loading: Bool
    let problem: String?
    let onOlder: () -> Void

    private struct Asked: Equatable {
        let first: String?
        let loading: Bool
    }

    var body: some View {
        if talk.offScreen {
            Text("This agent keeps no transcript: these are the last words on its screen.")
                .font(.footnote)
                .foregroundStyle(Honey.muted.color)
                .padding(.top, 8)
        } else if let problem {
            VStack(alignment: .leading, spacing: 4) {
                Text("What was said before did not come: \(problem)")
                    .font(.footnote)
                    .foregroundStyle(Honey.danger.color)
                Button("Try again", action: onOlder)
                    .frame(minHeight: 44)
            }
        } else if talk.older {
            ProgressView()
                .tint(Honey.accent.color)
                .frame(maxWidth: .infinity, minHeight: 44)
                // Once more for each part that came while this is still in sight, and after one it
                // was turned away for.
                .task(id: Asked(first: talk.rows.first?.id, loading: loading)) {
                    if !loading { onOlder() }
                }
        } else {
            Color.clear.frame(height: 0)
        }
    }
}
