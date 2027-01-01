import SwiftUI

/// That the agent waits for the person (`title`), while the card that says
/// for what is further down (Android: WaitsBelow in talk/TalkPane.kt).
struct WaitsBelow: View {
    let title: String
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            HStack(spacing: 12) {
                Text(title)
                    .bold()
                    .foregroundStyle(Honey.danger.color)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text("Show").foregroundStyle(Honey.accent.color)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(minHeight: 48)
            .background(Honey.surface.color)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("talk.waits")
    }
}
