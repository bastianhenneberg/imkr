import ImkrCore
import Observation

/// A machine a session can start on: `host` as the core names it, nil for the paired one.
struct Place: Hashable, Sendable {
    let host: String?
    let name: String
}

/// The "new session" form (Android: start/NewSessionViewModel.kt): the
/// machines that answer, the one chosen (`host`), the folder `dir` there and
/// the folders in it (nil while they are read), what the session runs at
/// first; `launch` while the machine starts it, `started` once it did. The
/// start is one of the app's `Launches`: it goes on when the form is left.
@MainActor
@Observable
final class NewSessionModel {
    /// The home on every machine, where the form starts.
    static let home = "~"

    private(set) var machines: [Place] = []
    private(set) var host: String?
    private(set) var dir = NewSessionModel.home
    private(set) var folders: [String]?
    private(set) var foldersProblem: (any Error)?
    var starts = SessionStarts.agent
    /// What this form started and waits for.
    private(set) var launch: Launch?
    private(set) var problem: (any Error)?
    private(set) var started: StartedSession?
    /// The session's name; empty: the folder's.
    var name = ""
    /// Typed into the agent once it is ready; never into a shell.
    var message = ""

    private let client: any ImkrClientProtocol
    private let launches: Launches
    private let machine: String
    /// Which listing is the latest: an older one's answer is dropped.
    private var listing = 0

    init(core: any Core, paired: Paired, launches: Launches) {
        client = core.client(paired)
        self.launches = launches
        machine = paired.machine
    }

    /// Where the session would start, as the name field suggests it: the folder's last name.
    var folderName: String { lastName(dir) }

    /// The machine starts it, and the form waits.
    var starting: Bool { launch != nil }

    /// Whether `dir` has a folder above it here: `~` goes on to `/`, `/` is the top.
    var canGoUp: Bool { dir != "/" }

    /// The machines from what the list saw last (`seen`), else asked; then
    /// the folders of the paired one's home.
    func load(seen: MachineState?) async {
        var state = seen
        if state == nil {
            state = try? await Blocking.run { [client] in try client.state() }
        }
        machines = (state?.machines ?? []).filter { $0.problem == nil }.map { Place(host: $0.host, name: $0.name) }
        await list()
    }

    /// The machine to start on; the folders are read there, from its home.
    func choose(_ host: String?) async {
        guard host != self.host else { return }
        self.host = host
        dir = Self.home
        problem = nil
        await list()
    }

    /// Into `folder`, one of those listed.
    func into(_ folder: String) async {
        dir = dir.hasSuffix("/") ? dir + folder : dir + "/" + folder
        await list()
    }

    /// One folder up; above the home is the top, `/`.
    func up() async {
        dir = Self.above(dir)
        await list()
    }

    /// Back to the home.
    func goHome() async {
        dir = Self.home
        await list()
    }

    /// The folder above `dir`, as Android's form walks up.
    static func above(_ dir: String) -> String {
        if dir == home || !dir.contains("/") { return "/" }
        if dir.hasPrefix(home + "/") && dir.filter({ $0 == "/" }).count == 1 { return home }
        guard let slash = dir.lastIndex(of: "/") else { return "/" }
        let above = String(dir[..<slash])
        return above.isEmpty ? "/" : above
    }

    /// Starts it; the machine answers once the agent is ready or asks something first.
    func start() async {
        guard !starting else { return }
        problem = nil
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let asked = NewSession(
            host: host, dir: dir, name: trimmed.isEmpty ? nil : trimmed, starts: starts,
            message: starts == .agent && !message.allSatisfy(\.isWhitespace) ? message : nil)
        let name = machines.first { $0.host == host }?.name ?? machine
        let begun = launches.begin(asked, machine: name, client: client)
        launch = begun.launch
        // Left meanwhile: the list says what came of it.
        guard let done = await begun.result.value, !done.left, launch != nil else { return }
        launches.drop(done.id)
        switch done.outcome {
        case .success(let session): started = session
        case .failure(let error):
            problem = error
            launch = nil
        case nil: break
        }
    }

    /// The form is left: what it started goes on in the background.
    func leave() {
        guard let launch else { return }
        launches.leave(launch.id)
        self.launch = nil
    }

    private func list() async {
        listing += 1
        let mine = listing
        let host = self.host
        let dir = self.dir
        folders = nil
        foldersProblem = nil
        let answer: Result<[String], any Error>
        do {
            answer = .success(try await Blocking.run { [client] in try client.folders(host: host, dir: dir) })
        } catch {
            answer = .failure(error)
        }
        guard mine == listing else { return }
        switch answer {
        case .success(let found):
            folders = found
        case .failure(let error):
            folders = []
            foldersProblem = error
        }
    }
}
