/// What one press on the microphone means, as voice messages in chat apps
/// take it: held, it records until let go; slid up `lockAt` points while
/// held, it locks and records on without the finger; slid left `cancelAt`
/// points, the recording is thrown away (the only way a press drops it); a
/// tap shorter than `tapSeconds` locks too, so a press alone needs no
/// holding. Pure: the screen feeds it the finger, a test feeds it numbers
/// (Android: pane/HoldGesture.kt).
struct HoldGesture {
    let lockAt: Double
    let cancelAt: Double
    let tapSeconds: Double
    /// Locked or cancelled: the rest of this press says nothing more.
    private var decided = false

    init(lockAt: Double, cancelAt: Double, tapSeconds: Double) {
        self.lockAt = lockAt
        self.cancelAt = cancelAt
        self.tapSeconds = tapSeconds
    }

    /// The finger went down: recording starts at once.
    func down() -> DictateStep { .start }

    /// The finger is `dx`, `dy` points from where it went down (up and left are negative).
    mutating func move(dx: Double, dy: Double) -> DictateStep? {
        if decided { return nil }
        if -dy >= lockAt {
            decided = true
            return .lock
        }
        if -dx >= cancelAt {
            decided = true
            return .cancel
        }
        return nil
    }

    /// The finger was lifted after `held` seconds: a tap locks, a hold stops.
    mutating func up(held: Double) -> DictateStep? {
        defer { decided = true }
        if decided { return nil }
        return held < tapSeconds ? .lock : .stop
    }

    /// The press was taken away without the finger lifted: the system cancelled
    /// it (the side button, a call, leaving the app), another gesture took it, or
    /// the button left the screen. A held recording ends and what was said goes
    /// into the draft, as when the app leaves the front (`.leave`): only sliding
    /// left throws a recording away. Which comes first, this or the app leaving,
    /// is not fixed (#1917). A locked recording goes on.
    mutating func takenAway() -> DictateStep? {
        if decided { return nil }
        decided = true
        return .leave
    }
}
