import Foundation
import ImkrCore

/// Where the choice and the live connection's place are kept between starts
/// of the app (Android: notify/NoticeStore.kt). Nothing secret: no address,
/// no key. Read and written on the main actor only, so that `firstTime`
/// cannot be raced.
@MainActor
protocol NoticeStore {
    func load() -> NoticeChoice
    func save(_ choice: NoticeChoice)
    /// The last event the live connection got from `machine`, to come back with.
    func after(_ machine: String) -> UInt64?
    func keepAfter(_ machine: String, id: UInt64)
    /// Whether the event `id` of `machine` arrives for the first time, noting
    /// it: one that comes again (a connection that came back, later a push
    /// beside the live connection) is shown once.
    func firstTime(_ machine: String, id: UInt64) -> Bool
}

/// How many events `firstTime` remembers: far more than arrive twice at once.
let rememberedEvents = 64

/// In the app's own defaults.
struct DefaultsNoticeStore: NoticeStore {
    /// The defaults' suite; nil, the app's own (a test passes one of its own).
    private let suite: String?

    init(suite: String? = nil) {
        self.suite = suite
    }

    private var defaults: UserDefaults {
        suite.flatMap(UserDefaults.init(suiteName:)) ?? .standard
    }

    func load() -> NoticeChoice {
        let kinds = switchedKinds.filter { kind in
            defaults.object(forKey: "notices.\(kind.key)") as? Bool ?? defaultKinds.contains(kind)
        }
        return NoticeChoice(on: defaults.bool(forKey: "notices.on"), kinds: Set(kinds))
    }

    func save(_ choice: NoticeChoice) {
        defaults.set(choice.on, forKey: "notices.on")
        for kind in switchedKinds {
            defaults.set(choice.kinds.contains(kind), forKey: "notices.\(kind.key)")
        }
    }

    func after(_ machine: String) -> UInt64? {
        defaults.string(forKey: "notices.after.\(machine)").flatMap { UInt64($0) }
    }

    func keepAfter(_ machine: String, id: UInt64) {
        // As text: a UInt64 does not fit the Int64 the defaults keep.
        defaults.set(String(id), forKey: "notices.after.\(machine)")
    }

    func firstTime(_ machine: String, id: UInt64) -> Bool {
        let event = "\(id)@\(machine)"
        let seen = defaults.stringArray(forKey: "notices.seen") ?? []
        if seen.contains(event) { return false }
        defaults.set(Array((seen + [event]).suffix(rememberedEvents)), forKey: "notices.seen")
        return true
    }
}
