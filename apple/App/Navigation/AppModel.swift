import ImkrCore
import Observation

/// Whether the device is paired, and with which machine: the pairing
/// screen until it is, the sessions after.
@MainActor
@Observable
final class AppModel {
    enum Phase: Equatable {
        case loading
        case unpaired
        case paired(Paired)
        /// The stored pairing could not be read: the store's words.
        case failed(String)
    }

    private(set) var phase: Phase = .loading
    /// Forgetting the pairing failed: the store's words.
    private(set) var problem: String?
    let core: any Core
    let store: any PairingStore

    init(core: any Core, store: any PairingStore) {
        self.core = core
        self.store = store
    }

    func load() async {
        do {
            let stored = try await Blocking.run { [store] in try store.load() }
            phase = stored.map(Phase.paired) ?? .unpaired
        } catch {
            phase = .failed(String(describing: error))
        }
    }

    /// Paired and stored by the pairing screen.
    func didPair(_ paired: Paired) {
        phase = .paired(paired)
    }

    /// Forgets the pairing on this device: pair again to come back. The
    /// machine keeps its entry until `imkr remote forget` there.
    func forget() async {
        do {
            try await Blocking.run { [store] in try store.forget() }
            problem = nil
            phase = .unpaired
        } catch {
            problem = String(describing: error)
        }
    }
}
