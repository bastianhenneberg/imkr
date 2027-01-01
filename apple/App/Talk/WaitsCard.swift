import SwiftUI

/// A card that stands out, for what an agent waits for, and the way to where
/// it is answered (Android: talk/AskCard.kt).
struct WaitsCard<Content: View>: View {
    let title: String
    let onTerminal: () -> Void
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.headline)
                .foregroundStyle(Honey.danger.color)
                .accessibilityAddTraits(.isHeader)
            content
            Button("Answer in the terminal", action: onTerminal)
                .buttonStyle(.borderedProminent)
                .foregroundStyle(Honey.onAccent.color)
                .controlSize(.large)
                .accessibilityIdentifier("talk.answer")
        }
        .foregroundStyle(Honey.text.color)
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay {
            RoundedRectangle(cornerRadius: 8).strokeBorder(Honey.danger.color, lineWidth: 2)
        }
    }
}
