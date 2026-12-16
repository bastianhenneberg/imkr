import Foundation
import ImkrCore
import Observation

/// The notepad of a pane, the one `Ctrl+B t` shows at the computer: read when
/// the pane opens, a note added from the `draft`, one handed to the agent
/// (typed in once it is idle, never into a question) or removed. A note is
/// named by its place and its text: when the notepad changed at the computer
/// in between, the machine refuses and the notepad is read again
/// (Android: pane/NotesViewModel.kt).
@MainActor
@Observable
final class NotesModel {
    /// The notepad as last read; nil until it was read once.
    private(set) var notes: [PaneNote]?
    /// A read or an edit is on its way.
    private(set) var busy = false
    /// The latest read or edit failed; what was typed is kept.
    private(set) var problem: ClientError?
    /// The latest read or edit failed in the core itself, not at the machine.
    private(set) var failure: String?
    /// The machine does not know this device any more.
    private(set) var unpaired = false
    /// The note being written; kept when adding it fails.
    var draft = ""

    @ObservationIgnored private let client: any ImkrClientProtocol
    @ObservationIgnored private let address: PaneAddress

    init(client: any ImkrClientProtocol, address: PaneAddress) {
        self.client = client
        self.address = address
    }

    /// The notes not handed to the agent yet: the number on the button.
    var open: Int? {
        notes?.count { !$0.sent }
    }

    /// Why the latest read or edit failed, in words.
    var said: String? {
        problem?.shown ?? failure
    }

    /// Reads the notepad again.
    func refresh() async {
        await edit(nil)
    }

    /// The machine counted `waiting` notes on the pane (its session list):
    /// when that is not what this notepad knows, a note came or went at the
    /// computer, and the notepad is read again.
    func counted(_ waiting: Int) async {
        if notes != nil && !busy && waiting != open { await refresh() }
    }

    /// Adds the draft as a note.
    func add() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        await edit(.add(text: text)) { [weak self] in self?.draft = "" }
    }

    /// Hands note `index` to the agent.
    func send(_ index: Int) async {
        guard let note = notes?[safe: index] else { return }
        await edit(.send(index: UInt32(index), text: note.text))
    }

    /// Removes note `index`.
    func remove(_ index: Int) async {
        guard let note = notes?[safe: index] else { return }
        await edit(.remove(index: UInt32(index), text: note.text))
    }

    /// Sends `change` (none only reads), then `done` if it was taken. A refusal reads the notepad again.
    private func edit(_ change: NotepadEdit?, done: () -> Void = {}) async {
        if change != nil && busy { return }
        busy = true
        do {
            let read = try await call(change)
            done()
            notes = read
            busy = false
            problem = nil
            failure = nil
        } catch {
            busy = false
            if let error = error as? ClientError {
                problem = error
                failure = nil
                unpaired = error == .NotPaired
                // Refused because the notepad changed at the computer: show it as it is now.
                if change != nil, case .Server = error, let read = try? await call(nil) {
                    notes = read
                }
            } else {
                problem = nil
                failure = problemText(error)
            }
        }
    }

    private func call(_ change: NotepadEdit?) async throws -> [PaneNote] {
        try await Blocking.run { [client, address] in
            try client.notepad(host: address.host, session: address.session, pane: address.pane, edit: change)
        }
    }
}

/// The notes of `pane` waiting for its agent: as its notepad was last `read`
/// here, else as the machine counted them in `session`'s list
/// (Android: notesWaiting in pane/PaneHeading.kt).
func notesWaiting(read: Int?, session: Session?, pane: UInt64) -> Int {
    read ?? session?.panes.first { $0.id == pane }.map { Int($0.notes) } ?? 0
}

extension Array {
    /// The element at `index`, or nil past either end.
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}
