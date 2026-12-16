import Foundation

/// Which groups of the session list are open, kept across launches by their
/// `Folds` keys (Android: sessions/Folds.kt). Nothing secret.
protocol FoldStore: Sendable {
    func load() -> [String: Bool]
    func save(_ key: String, open: Bool)
}

/// In the app's own defaults, under one entry.
struct DefaultsFoldStore: FoldStore {
    private let entry = "folds"

    func load() -> [String: Bool] {
        UserDefaults.standard.dictionary(forKey: entry) as? [String: Bool] ?? [:]
    }

    func save(_ key: String, open: Bool) {
        var folds = load()
        folds[key] = open
        UserDefaults.standard.set(folds, forKey: entry)
    }
}
