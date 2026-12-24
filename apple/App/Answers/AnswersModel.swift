import ImkrCore
import Observation

/// What the keeper of `session` (on `host` behind the paired machine)
/// answered the person, apart from its bees' messages; one answer whole, and
/// the draft of a reply to exactly that one (Android: answers/AnswersViewModel.kt).
@MainActor
@Observable
final class AnswersModel {
    /// The answers as last read, the newest first; nil until they were read once.
    private(set) var answers: [KeeperAnswer]?
    /// The latest read failed: `answers` may be old, or there are none.
    private(set) var readProblem: (any Error)?
    /// The answer shown whole, if one is.
    private(set) var opened: KeeperAnswer?
    /// A reply is on its way.
    private(set) var sending = false
    /// The reply reached the keeper.
    private(set) var sent = false
    /// The latest reply did not arrive; the draft is kept.
    private(set) var sendProblem: (any Error)?
    /// The machine does not know this device any more.
    private(set) var notPaired = false
    /// The reply being written; kept when sending fails.
    var draft = ""

    let session: String
    private let host: String?
    private let client: any ImkrClientProtocol
    /// The answer the draft was written to.
    private var draftedTo: UInt32?

    init(core: any Core, paired: Paired, host: String?, session: String) {
        self.host = host
        self.session = session
        client = core.client(paired)
    }

    /// Whether the draft can go now.
    var canReply: Bool { opened != nil && !sending && !draft.allSatisfy(\.isWhitespace) }

    /// Reads the answers again.
    func refresh() async {
        do {
            answers = try await Blocking.run { [client, host, session] in
                try client.answers(host: host, session: session)
            }
            readProblem = nil
        } catch {
            readProblem = error
            notPaired = notPaired || (error as? ClientError) == .NotPaired
        }
    }

    /// Shows `answer` whole; a draft for another one is dropped.
    func open(_ answer: KeeperAnswer) {
        if answer.id != draftedTo { draft = "" }
        draftedTo = answer.id
        opened = answer
        sent = false
        sendProblem = nil
    }

    /// Back to the list; the draft stays for the same answer.
    func close() {
        opened = nil
        sent = false
        sendProblem = nil
    }

    /// Sends the draft to the keeper as a reply to the answer shown.
    func reply() async {
        guard canReply, let id = opened?.id else { return }
        let text = draft
        sending = true
        sent = false
        sendProblem = nil
        do {
            try await Blocking.run { [client, host, session] in
                try client.reply(host: host, session: session, id: id, text: text)
            }
            // Another answer was opened meanwhile: its draft is not this one's.
            if draftedTo == id { draft = "" }
            sent = opened?.id == id
        } catch {
            if opened?.id == id { sendProblem = error }
            notPaired = notPaired || (error as? ClientError) == .NotPaired
        }
        sending = false
    }
}
