import ImkrCore
import Observation

/// One pane, live while it is on screen, and what is typed into it
/// (Android: pane/PaneViewModel.kt).
@MainActor
@Observable
final class PaneModel {
    let address: PaneAddress
    private(set) var screen: PaneScreen?
    /// Why the screen is not current: the machine's or the connection's
    /// words. The last screen stays shown under it.
    private(set) var problem: String?
    /// What is typed into the input line, not sent yet.
    var draft = ""
    private(set) var sending = false

    private let core: any Core
    private let paired: Paired
    private let client: any ImkrClientProtocol

    init(core: any Core, paired: Paired, address: PaneAddress) {
        self.core = core
        self.paired = paired
        self.address = address
        client = core.client(paired)
    }

    /// Watches the pane at this device's size until the calling task is
    /// cancelled.
    func watch(fit: PaneFit?, retryAfter: Double = 2) async {
        let watch = core.watchPane(paired, at: address, fit: fit)
        let updates = Blocking.updates(retryAfter: retryAfter, next: { try watch.next() }, stop: { watch.stop() })
        for await update in updates {
            switch update {
            case .success(.screen(let screen)):
                self.screen = screen
                problem = nil
            case .success(.problem(let detail)):
                problem = detail
            case .failure(let error):
                problem = problemText(error)
            }
        }
    }

    /// Types the draft into the pane, with Enter after it.
    func send() async {
        let text = draft
        guard !text.isEmpty, !sending else { return }
        sending = true
        defer { sending = false }
        do {
            try await Blocking.run { [client, address] in
                try client.send(
                    host: address.host, session: address.session, pane: address.pane, text: text, enter: true)
            }
            draft = ""
        } catch {
            problem = problemText(error)
        }
    }

    /// Types a key of the key bar.
    func type(_ key: PaneKey) async {
        do {
            try await Blocking.run { [client, address] in
                try client.keys(host: address.host, session: address.session, pane: address.pane, keys: [key])
            }
        } catch {
            problem = problemText(error)
        }
    }

    /// Gives the pane its own size back: this device no longer shows it.
    func release() async {
        do {
            try await Blocking.run { [client, address] in
                try client.release(host: address.host, session: address.session, pane: address.pane)
            }
        } catch {
            // Nobody looks any more; the machine ends the lease by itself.
            return
        }
    }
}
