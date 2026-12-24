import Foundation
import ImkrCore
import Observation

/// The sessions being started, apart from the form that asked: the machine
/// takes up to minutes until an agent is ready. What nobody waits for any
/// more (`leave`) stays listed, and is handed to `report` once it is through
/// (Android: start/Launches.kt).
@MainActor
@Observable
final class Launches {
    private(set) var all: [Launch] = []
    @ObservationIgnored private var last = 0
    @ObservationIgnored private let report: (Launch) -> Void

    init(report: @escaping (Launch) -> Void = { _ in }) {
        self.report = report
    }

    /// Those nobody waits for in the form: the list shows them.
    var background: [Launch] { all.filter(\.left) }

    /// The machine has not answered about one of them yet.
    var running: Bool { all.contains { $0.outcome == nil } }

    /// Starts what is `asked` on `machine`; `result` waits for what came of it.
    func begin(_ asked: NewSession, machine: String, client: any ImkrClientProtocol) -> Begun {
        last += 1
        let launch = Launch(id: last, asked: asked, machine: machine, since: .now)
        all.append(launch)
        let result = Task { () -> Launch? in
            let outcome: Result<StartedSession, any Error>
            do {
                outcome = .success(try await Blocking.run { try client.startSession(asked: asked) })
            } catch {
                outcome = .failure(error)
            }
            return finish(launch.id, outcome)
        }
        return Begun(launch: launch, result: result)
    }

    /// The person no longer waits for launch `id`: it stays listed.
    func leave(_ id: Int) {
        change(id) { $0.left = true }
    }

    /// Launch `id` was seen through: off the list.
    func drop(_ id: Int) {
        all.removeAll { $0.id == id }
    }

    /// The pairing is gone, and with it what it started.
    func clear() {
        all = []
    }

    private func finish(_ id: Int, _ outcome: Result<StartedSession, any Error>) -> Launch? {
        change(id) { $0.outcome = outcome }
        guard let launch = all.first(where: { $0.id == id }) else { return nil }
        if launch.left { report(launch) }
        return launch
    }

    private func change(_ id: Int, _ change: (inout Launch) -> Void) {
        guard let at = all.firstIndex(where: { $0.id == id }) else { return }
        change(&all[at])
    }
}

/// A launch just begun, and what comes of it: nil once its pairing is gone.
struct Begun {
    let launch: Launch
    let result: Task<Launch?, Never>
}
