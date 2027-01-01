import ImkrCore
import SwiftUI

/// The switch between the terminal and the conversation, at the end of the
/// windows' row: a ring, filled while the conversation shows (Android:
/// TalkSwitch in pane/PaneScreen.kt).
struct TalkSwitch: View {
    let talking: Bool
    let onTalk: (Bool) -> Void

    var body: some View {
        Button {
            onTalk(!talking)
        } label: {
            Image(systemName: "bubble.left.and.text.bubble.right")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(talking ? Honey.onAccent.color : Honey.accent.color)
                .frame(width: 34, height: 34)
                .background(Circle().fill(talking ? Honey.accent.color : .clear))
                .overlay { Circle().strokeBorder(talking ? .clear : Honey.subtle.color) }
                .frame(width: 48, height: Switcher.row)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Conversation")
        .accessibilityAddTraits(talking ? [.isSelected, .isToggle] : .isToggle)
        .accessibilityIdentifier("pane.talk")
    }
}

extension Session {
    /// Whether an agent runs in `pane`.
    func hasAgent(_ pane: UInt64) -> Bool {
        panes.contains { $0.id == pane && $0.agent != nil }
    }
}
