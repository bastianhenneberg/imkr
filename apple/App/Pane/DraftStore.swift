import Foundation
import ImkrCore

/// The drafts of the input lines, kept on the phone: when iOS ends the app in
/// the background (the screen locked mid-dictation, a call), a pane's draft is
/// there again when it opens (Android: the saved state in pane/PaneViewModel.kt).
/// A draft is kept until it is sent or emptied, or the device is unpaired.
protocol DraftStore: Sendable {
    func load(_ key: String) -> String
    /// Keeps `draft` under `key`; an empty one is removed.
    func save(_ key: String, _ draft: String)
    /// Unpaired: no draft is kept for the machine left.
    func forgetAll()
}

/// Where a pane's draft is kept: the pane of the machine the device is paired with.
func paneDraftKey(_ paired: Paired, _ address: PaneAddress) -> String {
    [paired.machine, paired.name, address.host ?? "", address.session, String(address.pane)]
        .joined(separator: "\u{1F}")
}

/// One file in the app's caches: left out of backups, readable after the
/// first unlock (a dictation may come back while the phone is locked).
final class FileDraftStore: DraftStore {
    /// The app's one store: every pane writes the same file, under one lock.
    static let shared = FileDraftStore()

    private let file: URL
    private let lock = NSLock()

    init(file: URL = URL.cachesDirectory.appending(path: "drafts.json")) {
        self.file = file
    }

    func load(_ key: String) -> String {
        lock.withLock { read()[key] ?? "" }
    }

    func save(_ key: String, _ draft: String) {
        lock.withLock {
            var drafts = read()
            guard drafts[key, default: ""] != draft else { return }
            drafts[key] = draft.isEmpty ? nil : draft
            write(drafts)
        }
    }

    func forgetAll() {
        lock.withLock { try? FileManager.default.removeItem(at: file) }
    }

    private func read() -> [String: String] {
        guard let data = try? Data(contentsOf: file) else { return [:] }
        return (try? JSONDecoder().decode([String: String].self, from: data)) ?? [:]
    }

    private func write(_ drafts: [String: String]) {
        guard !drafts.isEmpty else {
            try? FileManager.default.removeItem(at: file)
            return
        }
        guard let data = try? JSONEncoder().encode(drafts) else { return }
        try? data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }
}
