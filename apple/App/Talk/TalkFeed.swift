import ImkrCore

/// A conversation followed live, as the core does it (`TalkWatch`), so that
/// the models' tests can have a fake (Android: core/Core.kt).
protocol TalkFeed: Sendable {
    /// Waits for the next state; nil once stopped.
    func next() throws -> TalkUpdate?
    /// What was said before the first row, with all that is known.
    func older() throws -> Talk
    /// Ends following for good; a waiting `next` gives nil.
    func stop()
    /// A feed that goes on from what this one read.
    func goOn() -> any TalkFeed
}

extension TalkWatch: TalkFeed {
    func goOn() -> any TalkFeed { again() }
}
