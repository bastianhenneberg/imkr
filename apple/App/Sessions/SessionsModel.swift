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

    private let core: any Core
    private let paired: Paired
    private let foldStore: any FoldStore

    init(core: any Core, paired: Paired, folds: any FoldStore = DefaultsFoldStore()) {
        self.core = core
        self.paired = paired
        foldStore = folds
        self.folds = folds.load()
    }

    /// Opens or shuts a group, and keeps it so.
    func fold(_ key: String, open: Bool) {
        folds[key] = open
        foldStore.save(key, open: open)
    }

    /// Watches the sessions until the calling task is cancelled.
    func watch(retryAfter: Double = 3) async {
        let watch = core.watchState(paired)
        let updates = Blocking.updates(retryAfter: retryAfter, next: { try watch.next() }, stop: { watch.stop() })
        for await update in updates {
            switch update {
            case .success(let state):
                self.state = state
                problem = nil
                notPaired = false
            case .failure(let error):
                problem = problemText(error)
                notPaired = (error as? ClientError) == .NotPaired
            }
        }
    }
}
