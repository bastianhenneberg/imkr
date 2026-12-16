import Foundation

/// Whether a pane opened here takes the phone's size ("Phone size"), kept
/// across launches: on, the pane gets as many columns and rows as fit the
/// screen at a readable size and its programs draw for that; off, it keeps the
/// computer's size and is shown at the same readable size, wider than the
/// screen: moved sideways (Android: pane/PhoneSize.kt).
protocol PhoneSizeStore: Sendable {
    func load() -> Bool
    func save(_ on: Bool)
}

/// In the app's defaults: nothing secret, nothing a backup must leave out.
struct DefaultsPhoneSizeStore: PhoneSizeStore {
    private static let key = "pane.phoneSize"

    func load() -> Bool {
        UserDefaults.standard.object(forKey: Self.key) as? Bool ?? true
    }

    func save(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.key)
    }
}
