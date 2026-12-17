import ImkrCore

/// The kinds that have a switch, in the order the settings show them
/// (Android: notify/NoticeStore.kt).
let switchedKinds: [NoticeKind] = [.waiting, .question, .failed, .account, .done]

/// What the machine's `[push]` sends by default: everything but done.
let defaultKinds: Set<NoticeKind> = [.waiting, .question, .failed, .account]

/// Whether notifications are `on`, and of which `kinds`.
struct NoticeChoice: Hashable, Sendable {
    var on = false
    var kinds = defaultKinds

    /// Whether a notice of `kind` is shown: a test always, while on.
    func shows(_ kind: NoticeKind) -> Bool {
        on && (kind == .test || kinds.contains(kind))
    }
}

extension NoticeKind {
    /// What its switch says, and the group its notifications go in
    /// (Android: the channel's title, res/values/strings.xml).
    var title: String {
        switch self {
        case .waiting, .test: String(localized: "An agent waits for you")
        case .failed: String(localized: "An agent failed")
        case .account: String(localized: "An agent's account ran out")
        case .done: String(localized: "An agent is done")
        case .question: String(localized: "A keeper asks you something")
        }
    }

    /// Its name in the app's defaults and in a notification's group.
    var key: String {
        switch self {
        case .waiting: "waiting"
        case .failed: "failed"
        case .account: "account"
        case .done: "done"
        case .test: "test"
        case .question: "question"
        }
    }
}
