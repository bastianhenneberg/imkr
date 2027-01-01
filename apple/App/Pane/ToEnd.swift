import SwiftUI

/// Back to the end of the pane's text or its conversation, under the thumb.
struct ToEnd: View {
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            Image(systemName: "arrow.down")
                .font(.system(size: 17, weight: .semibold))
                .frame(width: 40, height: 40)
                .background(RoundedRectangle(cornerRadius: 12).fill(Honey.subtle.color))
                .foregroundStyle(Honey.accent.color)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("To the end")
        .accessibilityIdentifier("pane.toEnd")
    }
}
