import Foundation

/// Which panes show the conversation instead of the terminal, kept across
/// launches. The terminal is what a pane shows until the person asks for the
/// other (Android: talk/TalkChoice.kt).
protocol TalkChoice: Sendable {
    func load(_ address: PaneAddress) -> Bool
    func save(_ address: PaneAddress, _ talk: Bool)
    /// The pairing is gone, and with it the panes chosen for.
    func forgetAll()
}

/// In the app's defaults: names of sessions, nothing secret.
struct DefaultsTalkChoice: TalkChoice {
    private static let key = "pane.talk"

    func load(_ address: PaneAddress) -> Bool {
        chosen.contains(name(address))
    }

    func save(_ address: PaneAddress, _ talk: Bool) {
        let others = chosen.filter { $0 != name(address) }
        UserDefaults.standard.set(talk ? others + [name(address)] : others, forKey: Self.key)
    }

    func forgetAll() {
        UserDefaults.standard.removeObject(forKey: Self.key)
    }

    private var chosen: [String] {
        UserDefaults.standard.stringArray(forKey: Self.key) ?? []
    }

    /// No machine or session name holds a line break.
    private func name(_ address: PaneAddress) -> String {
        [address.host ?? "", address.session, String(address.pane)].joined(separator: "\n")
    }
}
