import ImkrCore
import Observation

/// An entry of the board, by its number: F*n* or A*n*.
enum BoardEntry: Hashable, Sendable, Identifiable {
    case question(UInt32)
    case reply(UInt32)

    var id: Self { self }
}

/// The question board of a keeper's session (on `host` behind the paired
/// machine): its open questions, the latest answers both ways, and one of
/// them whole — an open question answered with the draft, word for word;
/// `open` first, once the board shows it, from a tapped notification
/// (Android: questions/QuestionsViewModel.kt).
@MainActor
@Observable
final class QuestionsModel {
    /// The board as last read; nil until it was read once.
    private(set) var board: SessionBoard?
    private(set) var reading = false
    /// The latest read failed: `board` may be old, or there is none.
    private(set) var readProblem: (any Error)?
    /// The entry shown whole, if one is open: `open` and `close` it, the
    /// sheet sets it to nil as it goes.
    var opened: BoardEntry?
    /// An answer is on its way.
    private(set) var sending = false
    /// The latest answer was refused or did not arrive; the draft is kept.
    private(set) var sendProblem: (any Error)?
    /// The machine does not know this device any more.
    private(set) var notPaired = false
    /// The answer being written; kept when sending fails.
    var draft = ""

    let host: String?
    let session: String
    private let client: any ImkrClientProtocol
    /// The question a tapped notification named, opened once the board is read.
    private var opening: UInt32?

    init(core: any Core, paired: Paired, host: String?, session: String, open: UInt32? = nil) {
        self.host = host
        self.session = session
        client = core.client(paired)
        opening = open
    }

    /// The question shown whole: open or answered.
    var question: BoardQuestion? {
        guard case .question(let id) = opened, let board else { return nil }
        return (board.open + board.answered).first { $0.id == id }
    }

    /// The keeper's answer shown whole.
    var reply: KeeperAnswer? {
        guard case .reply(let id) = opened else { return nil }
        return board?.answers.first { $0.id == id }
    }

    /// Reads the board again.
    func refresh() async {
        reading = true
        defer { reading = false }
        do {
            board = try await Blocking.run { [client, host, session] in
                try client.questions(host: host, session: session)
            }
            readProblem = nil
            if let id = opening, let board {
                opening = nil
                if (board.open + board.answered).contains(where: { $0.id == id }) { open(.question(id)) }
            }
        } catch {
            readProblem = error
            notPaired = notPaired || (error as? ClientError) == .NotPaired
        }
    }

    func open(_ entry: BoardEntry) {
        if entry != opened { draft = "" }
        opened = entry
        sendProblem = nil
    }

    /// Closes the entry; the draft stays for the same question.
    func close() {
        opened = nil
        sendProblem = nil
    }

    /// Puts the keeper's recommendation into the draft, to send or change.
    func recommend() {
        if let recommend = question?.recommend { draft = recommend }
    }

    /// Answers the open question with the draft, word for word. Refused (it
    /// was answered meanwhile), the draft stays and the board is read again,
    /// so the entry shows the answer that counts.
    func answer() async {
        guard let question, question.open, !draft.allSatisfy(\.isWhitespace), !sending else { return }
        let text = draft
        let id = question.id
        sending = true
        sendProblem = nil
        do {
            try await Blocking.run { [client, host, session] in
                try client.answerQuestion(host: host, session: session, id: id, text: text)
            }
            draft = ""
            opened = nil
        } catch {
            sendProblem = error
            notPaired = notPaired || (error as? ClientError) == .NotPaired
        }
        sending = false
        await refresh()
    }
}

/// A machine without the question board says 404: its imkr is older.
func boardProblemText(_ error: any Error) -> String {
    if case .Server(let status, _) = error as? ClientError, status == 404 {
        return String(localized: "The imkr on this machine is too old for questions: update it there.")
    }
    return problemText(error)
}
