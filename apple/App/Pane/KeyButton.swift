import ImkrCore

/// A key of the key bar, as the Android app has them (pane/KeyBar.kt): what
/// it types, what VoiceOver says, and its symbol where a keyboard's own is
/// unmistakable (Tab, Enter, the arrows), else its name (Esc, Ctrl-C, Clear).
struct KeyButton: Sendable {
    let key: PaneKey
    let spoken: String
    /// An SF Symbol; nil: the key shows `name`.
    let symbol: String?
    let name: String

    static let all = [
        KeyButton(key: .esc, spoken: String(localized: "Escape"), symbol: nil, name: "Esc"),
        KeyButton(key: .tab, spoken: String(localized: "Tab"), symbol: "arrow.right.to.line", name: "Tab"),
        KeyButton(key: .up, spoken: String(localized: "Up"), symbol: "arrow.up", name: "Up"),
        KeyButton(key: .down, spoken: String(localized: "Down"), symbol: "arrow.down", name: "Down"),
        KeyButton(key: .left, spoken: String(localized: "Left"), symbol: "arrow.left", name: "Left"),
        KeyButton(key: .right, spoken: String(localized: "Right"), symbol: "arrow.right", name: "Right"),
        KeyButton(key: .enter, spoken: String(localized: "Enter"), symbol: "return", name: "Enter"),
        KeyButton(key: .ctrlC, spoken: String(localized: "Control C"), symbol: nil, name: "Ctrl-C"),
        // Ctrl-L: a shell clears its screen, an agent draws its own anew; nothing typed is sent.
        KeyButton(key: .ctrlL, spoken: String(localized: "Clear"), symbol: nil, name: "Clear"),
    ]
}
