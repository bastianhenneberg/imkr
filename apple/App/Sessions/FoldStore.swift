import Foundation

/// Which groups of the session list are open, kept across launches by their
/// `Folds` keys, and the list's filter (Android: sessions/Folds.kt). Nothing
/// secret.
protocol FoldStore: Sendable {
    func load() -> [String: Bool]
    func save(_ key: String, open: Bool)
    func loadFilter() -> ListFilter
    func saveFilter(_ filter: ListFilter)
}

/// In the app's own defaults: the folds under one entry, the filter apart.
struct DefaultsFoldStore: FoldStore {
    private let entry = "folds"
    private let needsMe = "needs_me"
    private let machine = "machine"
    /// The defaults' suite; nil, the app's own (a test passes one of its own).
    private let suite: String?

    init(suite: String? = nil) {
        self.suite = suite
    }

    private var defaults: UserDefaults {
        suite.flatMap(UserDefaults.init(suiteName:)) ?? .standard
    }

    func load() -> [String: Bool] {
        defaults.dictionary(forKey: entry) as? [String: Bool] ?? [:]
    }

    func save(_ key: String, open: Bool) {
        var folds = load()
        folds[key] = open
        defaults.set(folds, forKey: entry)
    }

    func loadFilter() -> ListFilter {
        ListFilter(needsMe: defaults.bool(forKey: needsMe), machine: defaults.string(forKey: machine))
    }

    func saveFilter(_ filter: ListFilter) {
        defaults.set(filter.needsMe, forKey: needsMe)
        defaults.set(filter.machine, forKey: machine)
    }
}
