import Foundation
import ImkrCore
import Observation

/// The paired machine's sessions, live while the list is on screen (Android:
/// sessions/SessionsViewModel.kt).
@MainActor
@Observable
final class SessionsModel {
    private(set) var state: MachineState?
    /// Why the list is not current: the connection's problem. The last
    /// state stays shown under it.
    private(set) var problem: String?
    /// The machine does not know this device any more: pair again.
    private(set) var notPaired = false
    /// Which groups are open or shut where the person chose; the rest as `Folds` starts them.
    private(set) var folds: [String: Bool]
    /// Which sessions are shown, kept across launches.
    private(set) var filter: ListFilter
    /// Pulled to refresh: the machine is being asked.
    private(set) var refreshing = false
    /// Marking a session "later at the computer" (or taking it off) failed.
    private(set) var markProblem: String?
    /// Closing a session failed.
    private(set) var closeProblem: String?

    private let core: any Core
    private let paired: Paired
    private let client: any ImkrClientProtocol
    private let foldStore: any FoldStore
    private let appVersion: String

    init(
        core: any Core, paired: Paired, folds: any FoldStore = DefaultsFoldStore(),
        appVersion: String = Bundle.main.appVersion
    ) {
        self.core = core
        self.paired = paired
        client = core.client(paired)
        foldStore = folds
        self.appVersion = appVersion
        self.folds = folds.load()
        filter = folds.loadFilter()
    }

    /// The machine's imkr release when it is newer than this app.
    var update: Release? {
        state.flatMap { updateFor(app: appVersion, machine: $0.version) }
    }

    /// Opens or shuts a group, and keeps it so.
    func fold(_ key: String, open: Bool) {
        folds[key] = open
        foldStore.save(key, open: open)
    }

    /// Shows the sessions `filter` leaves, and keeps it so.
    func show(_ filter: ListFilter) {
        self.filter = filter
        foldStore.saveFilter(filter)
    }

    /// Watches the sessions until the calling task is cancelled.
    func watch(retryAfter: Double = 3) async {
        let watch = core.watchState(paired)
        let updates = Blocking.updates(retryAfter: retryAfter, next: { try watch.next() }, stop: { watch.stop() })
        for await update in updates {
            switch update {
            case .success(let state):
                shown(state)
            case .failure(let error):
                failed(error)
            }
        }
    }

    /// Pull to refresh: asks the machine at once, beside the live watch.
    func refresh() async {
        refreshing = true
        defer { refreshing = false }
        do {
            shown(try await Blocking.run { [client] in try client.state() })
        } catch {
            failed(error)
        }
    }

    /// Marks `session` "later at the computer" from this phone (`on`), or
    /// takes the mark off; the list is read again, so it shows what the
    /// machine now says.
    func later(_ session: Session, on: Bool) async {
        markProblem = nil
        let (host, name) = (session.host, session.name)
        do {
            try await Blocking.run { [client] in try client.setLater(host: host, session: name, on: on) }
        } catch {
            markProblem = problemText(error)
        }
        await refresh()
    }

    /// Closes `session`, ending every program in it; the list is read
    /// again, so it is gone from it.
    func close(_ session: Session) async {
        closeProblem = nil
        let (host, name) = (session.host, session.name)
        do {
            try await Blocking.run { [client] in try client.shut(host: host, session: name, what: .session) }
        } catch {
            closeProblem = problemText(error)
        }
        await refresh()
    }

    private func shown(_ state: MachineState) {
        self.state = state
        problem = nil
        notPaired = false
    }

    private func failed(_ error: any Error) {
        problem = problemText(error)
        notPaired = (error as? ClientError) == .NotPaired
    }
}

extension Bundle {
    /// The app's version, as the release sets it: imkr's.
    var appVersion: String {
        object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    }
}
