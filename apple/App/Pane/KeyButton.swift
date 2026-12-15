import ImkrCore

/// A key of the key bar: what it types, what it shows, what VoiceOver says.
struct KeyButton: Sendable {
    let key: PaneKey
    let label: String
    let spoken: String

    static let all = [
        KeyButton(key: .esc, label: "Esc", spoken: String(localized: "Escape")),
        KeyButton(key: .tab, label: "Tab", spoken: String(localized: "Tab")),
        KeyButton(key: .up, label: "↑", spoken: String(localized: "Up")),
        KeyButton(key: .down, label: "↓", spoken: String(localized: "Down")),
        KeyButton(key: .left, label: "←", spoken: String(localized: "Left")),
        KeyButton(key: .right, label: "→", spoken: String(localized: "Right")),
        KeyButton(key: .enter, label: "⏎", spoken: String(localized: "Enter")),
        KeyButton(key: .ctrlC, label: "^C", spoken: String(localized: "Control C")),
    ]
}
