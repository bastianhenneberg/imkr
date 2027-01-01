import ImkrCore
import Observation

/// The conversation in a pane, followed live while it is on screen. What was
/// read stays when the connection is lost or the terminal is looked at; it
/// goes on from there (Android: talk/TalkViewModel.kt).
@MainActor
@Observable
final class TalkModel {
    private(set) var state = TalkState()
    /// The machine does not know this device any more.
    private(set) var unpaired = false

    @ObservationIgnored private let address: PaneAddress
    @ObservationIgnored private let client: any ImkrClientProtocol
    @ObservationIgnored private let feed: any TalkFeed

    init(core: any Core, paired: Paired, address: PaneAddress) {
        self.address = address
        client = core.client(paired)
        feed = core.watchTalk(paired, at: address)
    }

    /// Shows what is said until the calling task is cancelled; a lost connection is made again.
    func follow(retryAfter: Double = 2) async {
        guard !unpaired else { return }
        // Another look: the machine may be updated since, and what was read can be old.
        state.tooOld = false
        state.live = false
        // Stopping a feed is for good: each look goes on from what was read.
        let feed = feed.goOn()
        for await update in Blocking.updates(
            retryAfter: retryAfter, next: { try feed.next() }, stop: { feed.stop() })
        {
            switch update {
            case .success(.now(let talk)):
                state.take(talk)
                state.problem = nil
                state.live = true
            case .success(.problem(let detail)):
                // What /api/read says for the same: the machine's words.
                state.live = false
                state.problem = ClientError.Server(status: 409, detail: detail).shown
            case .failure(let error):
                state.live = false
                switch error as? ClientError {
                case .NotPaired:
                    unpaired = true
                    return
                case .Server(404, _):
                    // A machine without /api/conversation.
                    state.tooOld = true
                    return
                default:
                    state.problem = problemText(error)
                }
            }
        }
    }

    /// Gets what was said before the first row.
    func older() async {
        guard !state.loadingOlder, state.talk?.older == true else { return }
        state.loadingOlder = true
        state.olderProblem = nil
        do {
            state.take(try await Blocking.run { [feed] in try feed.older() })
        } catch {
            state.olderProblem = problemText(error)
        }
        state.loadingOlder = false
    }

    /// Asks for all of the row or step at `order`.
    func open(_ order: UInt64) async {
        state.opened = Opened(order: order)
        var opened = Opened(order: order)
        do {
            opened.whole = try await Blocking.run { [client, address] in
                try client.talkEntry(
                    host: address.host, session: address.session, pane: address.pane, order: order)
            }
        } catch {
            opened.problem = problemText(error)
        }
        // Put away, or another one opened meanwhile.
        if state.opened?.order == order { state.opened = opened }
    }

    /// The opened row or step is put away.
    func shut() {
        state.opened = nil
    }
}
