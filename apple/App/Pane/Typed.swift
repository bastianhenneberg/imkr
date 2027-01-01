import ImkrCore

/// What typing straight into a pane sends: text as it is, or keys (Android: pane/Typed.kt).
enum Typed: Equatable, Sendable {
    case text(String)
    case keys([PaneKey])

    /// What the keyboard inserted: text, a line break in it an Enter.
    static func inserted(_ text: String) -> [Typed] {
        var typed: [Typed] = []
        for (line, part) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            if line > 0 { typed.append(.keys([.enter])) }
            if !part.isEmpty { typed.append(.text(String(part))) }
        }
        return typed
    }
}

/// `typed` in as few calls as keep its order: neighbouring texts in one, neighbouring keys in one.
func inRuns(_ typed: [Typed]) -> [Typed] {
    typed.reduce(into: []) { runs, next in
        switch (runs.last, next) {
        case (.text(let last)?, .text(let more)):
            runs[runs.count - 1] = .text(last + more)
        case (.keys(let last)?, .keys(let more)):
            runs[runs.count - 1] = .keys(last + more)
        default:
            runs.append(next)
        }
    }
}

/// Types what came straight from the keyboard into a pane through `type`,
/// one call after the other. Nothing is dropped, also while something else is
/// typed: it waits its turn, and what comes within `batch` goes along in as
/// few calls as keep its order. When a call fails (`type` says false) the rest
/// of that batch is dropped, as it would land out of place. `typed` follows
/// each batch. A batch with something typed where a dialog is not seen
/// (`noDialog`) goes as that.
@MainActor
final class Typist {
    /// How long typing straight into a pane gathers keys before it sends them.
    static let batch = Duration.milliseconds(30)

    private var waiting: [(typed: Typed, noDialog: Bool)] = []
    private var typing = false
    private let type: @MainActor (Typed, _ noDialog: Bool) async -> Bool
    private let typed: @MainActor () -> Void

    init(
        typed: @escaping @MainActor () -> Void = {},
        type: @escaping @MainActor (Typed, _ noDialog: Bool) async -> Bool
    ) {
        self.typed = typed
        self.type = type
    }

    func type(_ more: [Typed], noDialog: Bool) {
        waiting += more.map { ($0, noDialog) }
        guard !typing, !waiting.isEmpty else { return }
        typing = true
        Task { await typeAll() }
    }

    private func typeAll() async {
        while !waiting.isEmpty {
            try? await Task.sleep(for: Self.batch)
            let batch = waiting
            waiting = []
            let noDialog = batch.contains(where: \.noDialog)
            for run in inRuns(batch.map(\.typed)) {
                guard await type(run, noDialog) else { break }
            }
            typed()
        }
        typing = false
    }
}
