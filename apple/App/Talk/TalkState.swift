import ImkrCore

/// What the conversation shows, from its model (Android: TalkUiState).
struct TalkState: Equatable {
    /// What was said; nil until it came once.
    var talk: Talk?
    /// It is not up to date, and why.
    var problem: String?
    /// The machine's imkr cannot tell a conversation: only the terminal shows it.
    var tooOld = false
    /// What came before the first row is on its way.
    var loadingOlder = false
    /// What was said before could not be had.
    var olderProblem: String?
    /// A row or step opened to see all of it.
    var opened: Opened?
    /// `talk` is what the agent shows now, as far as is known.
    var live = false

    /// Whether keys may go to the pane from here, where its screen is not
    /// seen: not into a dialog, which only the terminal shows, and not while
    /// it is not known whether there is one.
    var typing: Bool { live && talk?.waits == false }

    /// Takes `new`, unless a newer one came first: older rows and changes come on two threads.
    mutating func take(_ new: Talk) {
        if let talk, new.number < talk.number { return }
        talk = new
    }
}

extension Talk {
    /// The agent waits for the person.
    var waits: Bool { asks != nil || state == .blocked }
}

/// A row or step asked for whole: on its way until `whole` or `problem` is there.
struct Opened: Equatable, Identifiable {
    let order: UInt64
    var whole: TalkWhole?
    var problem: String?

    var id: UInt64 { order }
}

/// What the conversation asks for (Android: TalkActions).
struct TalkActions {
    /// What was said before the first row.
    var older: () -> Void = {}
    /// All of the row or step at this order.
    var open: (UInt64) -> Void = { _ in }
    /// What was opened is put away.
    var shut: () -> Void = {}
    /// Shows the terminal instead.
    var terminal: () -> Void = {}
}
