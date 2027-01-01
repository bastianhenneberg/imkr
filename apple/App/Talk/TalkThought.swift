import SwiftUI

/// What the agent thought: its beginning, a tap shows the rest.
struct TalkThought: View {
    let text: String
    /// All of it at once, nothing to unfold.
    let whole: Bool
    let goesOn: Bool
    @Binding var unfolded: Bool

    var body: some View {
        Button {
            unfolded.toggle()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                if !goesOn {
                    Text("Thought").font(.caption.weight(.medium))
                }
                Text(text)
                    .font(.subheadline)
                    .italic()
                    .lineLimit(whole || unfolded ? nil : 2)
                    .multilineTextAlignment(.leading)
            }
            .foregroundStyle(Honey.muted.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(whole)
        .accessibilityValue(whole ? Text(verbatim: "") : unfolded ? Text("Unfolded") : Text("Folded"))
        .accessibilityHint(whole ? Text(verbatim: "") : unfolded ? Text("Fold away") : Text("Open"))
    }
}
