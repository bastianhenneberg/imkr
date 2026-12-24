import ImkrCore

/// Where a tap on a notification goes.
enum NoticeOpen: Hashable, Sendable {
    /// An agent's pane.
    case pane(PaneAddress)
    /// A keeper's board, its question `question` open to answer.
    case questions(host: String?, session: String, question: UInt32?)
}

/// What a notice looks like as a notification, and where a tap goes
/// (Android: `Shown` in notify/Notices.kt).
struct ShownNotice: Hashable, Sendable {
    let kind: NoticeKind
    let title: String
    /// Under the title, small; nil for none.
    var subtitle: String?
    let body: String
    /// One notification per pane, and one per question: a newer one replaces the older.
    let id: String
    /// The pane or question a tap opens; nil opens the app (a test).
    let open: NoticeOpen?
}

/// `notice` as a notification: the one place that turns an event of the
/// machine into what the phone shows, whichever way it came (live now; a
/// push through Apple later would take the same way). A keeper's question
/// comes with its number only; `asked` is its text, read from the machine,
/// if that worked.
func shownNotice(_ notice: Notice, asked: String? = nil) -> ShownNotice {
    switch notice.kind {
    case .question:
        return asking(notice, asked: asked)
    case .test:
        return ShownNotice(
            kind: .test, title: String(localized: "\(notice.machine) can reach this phone"),
            body: String(localized: "A test from imkr push test."), id: "test", open: nil)
    case .waiting, .failed, .account, .done:
        let at = PaneAddress(
            host: notice.host, session: notice.session, pane: notice.pane,
            label: paneLabel(program: notice.agent, session: notice.session))
        return ShownNotice(
            kind: notice.kind,
            title: "\(notice.agent) \(notice.text)",
            // As text: a number would be grouped by the locale.
            body: String(
                localized: "\(notice.session) on \(notice.machine), window \(String(notice.window))"),
            id: ["pane", notice.host ?? "", notice.session, String(notice.pane)].joined(separator: "/"),
            open: .pane(at))
    }
}

/// A keeper's question: its first line in the title, all of it below, one
/// notification per question.
private func asking(_ notice: Notice, asked: String?) -> ShownNotice {
    let number = String(notice.question ?? 0)
    let place = String(localized: "F\(number) on \(notice.machine)")
    let id = ["question", notice.host ?? "", notice.session, number].joined(separator: "/")
    let open = NoticeOpen.questions(host: notice.host, session: notice.session, question: notice.question)
    guard let asked, let first = asked.split(separator: "\n", omittingEmptySubsequences: false).first else {
        return ShownNotice(
            kind: .question, title: String(localized: "Keeper \(notice.session) asks F\(number)"),
            body: place, id: id, open: open)
    }
    return ShownNotice(
        kind: .question, title: String(localized: "Keeper \(notice.session) asks: \(String(first))"),
        subtitle: place, body: asked, id: id, open: open)
}

/// What came of `launch`, started in the background; nil while it is starting.
func shownLaunch(_ launch: Launch) -> ShownNotice? {
    guard launch.outcome != nil else { return nil }
    let place = String(localized: "on \(launch.machine)")
    guard let started = launch.started, let at = launch.route?.panes.first else {
        return ShownNotice(kind: .failed, title: launch.said, body: place, id: "launch/\(launch.id)", open: nil)
    }
    return ShownNotice(
        kind: started.asking ? .waiting : .done, title: launch.said, body: place,
        id: ["pane", at.host ?? "", at.session, String(at.pane)].joined(separator: "/"), open: .pane(at))
}

/// What a notification carries for its tap, as text only: it goes into the
/// notification's `userInfo` (and would come the same way in a push).
func tapInfo(_ open: NoticeOpen?) -> [String: String] {
    switch open {
    case .pane(let at):
        var info = ["open": "pane", "session": at.session, "pane": String(at.pane), "label": at.label]
        info["host"] = at.host
        return info
    case .questions(let host, let session, let question):
        var info = ["open": "questions", "session": session]
        info["host"] = host
        info["question"] = question.map { String($0) }
        return info
    case nil:
        return [:]
    }
}

/// Where a tapped notification's `tapInfo` goes; nil for anything else.
func tapped(_ info: [AnyHashable: Any]) -> NoticeOpen? {
    guard let session = info["session"] as? String else { return nil }
    let host = info["host"] as? String
    switch info["open"] as? String {
    case "pane":
        guard let pane = (info["pane"] as? String).flatMap({ UInt64($0) }) else { return nil }
        let label = info["label"] as? String ?? session
        return .pane(PaneAddress(host: host, session: session, pane: pane, label: label))
    case "questions":
        let question = (info["question"] as? String).flatMap { UInt32($0) }
        return .questions(host: host, session: session, question: question)
    default:
        return nil
    }
}
