import Foundation
import ImkrCore

/// A session being started: what was `asked`, on `machine`, `since` when;
/// `left` once the person went on in the app without waiting for it;
/// `outcome` once the machine answered (Android: start/Launches.kt).
struct Launch: Identifiable, Sendable {
    let id: Int
    let asked: NewSession
    let machine: String
    let since: Date
    var left = false
    var outcome: Result<StartedSession, any Error>?

    /// What the machine started, once it did.
    var started: StartedSession? { try? outcome?.get() }

    /// The session's name: the one given, or the folder's until the machine says.
    var name: String { started?.session ?? asked.name ?? lastName(asked.dir) }

    /// The started session's pane, under what it runs.
    var route: WindowRoute? {
        let program = asked.starts == .agent ? String(localized: "Agent") : String(localized: "Shell")
        return started.map { WindowRoute(started: $0, program: program) }
    }

    /// How it goes, in a line: starting, ready, asking, or why it did not start.
    var said: String {
        switch outcome {
        case nil:
            return String(localized: "Starting \(name)")
        case .success(let started):
            return started.asking
                ? String(localized: "\(name) asks you something first") : String(localized: "\(name) is ready")
        case .failure(let error):
            // The connection went, as it does when iOS stops the app: the machine may have gone on.
            if case .Unreachable = error as? ClientError {
                return String(
                    localized: "No answer about \(name): see in the list whether it started. \(problemText(error))")
            }
            return String(localized: "\(name) did not start. \(problemText(error))")
        }
    }
}

/// The last folder of `dir`; the home or the top as it is written.
func lastName(_ dir: String) -> String {
    let trimmed = dir.hasSuffix("/") && dir != "/" ? String(dir.dropLast()) : dir
    let last = trimmed.split(separator: "/", omittingEmptySubsequences: false).last.map(String.init) ?? ""
    return last.isEmpty ? dir : last
}
