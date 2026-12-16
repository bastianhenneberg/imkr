import CoreGraphics
import Observation

/// The mouse wheel over a pane, for a program that scrolls its own text (a
/// full screen agent's transcript, which the pane's text does not hold).
/// `ask` asks the machine to turn it some notches, positive up, and answers
/// whether the program took them; turns asked for while one is under way go
/// as one (Android: pane/Wheel.kt).
@MainActor
@Observable
final class Wheel {
    /// Notches the program scrolled back from its end.
    private(set) var back = 0
    /// The latest turn failed: the machine is too old, or out of reach.
    private(set) var problem: String?

    @ObservationIgnored private var pending = 0
    @ObservationIgnored private var turning = false
    @ObservationIgnored private let ask: @MainActor (Int) async -> Result<Bool, any Error>

    /// Notches more than twice the way back that `toEnd` turns down.
    static let endMargin = 5

    init(ask: @escaping @MainActor (Int) async -> Result<Bool, any Error>) {
        self.ask = ask
    }

    /// A drag past the text the phone holds: `lines` notches, positive up.
    func turn(_ lines: Int) {
        pending += lines
        guard !turning else { return }
        turning = true
        Task {
            while pending != 0 {
                let lines = pending
                pending = 0
                take(lines, await ask(lines))
            }
            turning = false
        }
    }

    /// Back to the program's end: the notches it scrolled back turned down
    /// again, twice and a few more. A program may go further one way than the
    /// other (Claude Code speeds up on a burst of notches); past its end a
    /// notch down does nothing.
    func toEnd() {
        if back > 0 { turn(-(back * 2 + Self.endMargin)) }
    }

    private func take(_ lines: Int, _ answer: Result<Bool, any Error>) {
        switch answer {
        case .success(true):
            back = max(0, back + lines)
            problem = nil
        case .success(false):
            problem = nil
        case .failure(let error):
            problem = problemText(error)
        }
    }
}

/// A drag past the text's edge as turns of a mouse wheel: one notch for
/// every `step` points, positive up to older lines. What is left over waits
/// for the rest of the drag; a turn the other way starts afresh (Android `Notches`).
struct Notches {
    private var left: CGFloat = 0

    /// The whole notches `points` more past the edge make, the rest kept.
    mutating func take(_ points: CGFloat, step: CGFloat) -> Int {
        if points == 0 { return 0 }
        if left != 0 && (left > 0) != (points > 0) { left = 0 }
        left += points
        let size = max(step, 1)
        let notches = Int(left / size)
        left -= CGFloat(notches) * size
        return notches
    }
}

/// How many lines further down than in `before` the lines being read are in
/// `after`: read `fromBottom` lines above the bottom line, the `window` lines
/// that end there are looked for in `after`, from where they were upwards
/// (new lines come in at the bottom, old ones leave at the top). 0 when
/// nothing moved, nil when they are not there any more (Android `linesAdded`).
func linesAdded(_ before: [Substring], _ after: [Substring], fromBottom: Int, window: Int) -> Int? {
    let end = before.count - 1 - fromBottom
    if end < 0 { return nil }
    let read = before[max(0, end - window + 1)...end]
    // Where the lines being read end in `after` if nothing moved.
    let last = after.count - 1 - fromBottom
    let most = last - read.count + 1
    guard most >= 0 else { return nil }
    return (0...most).first { added in
        after[(last - added - read.count + 1)...(last - added)].elementsEqual(read)
    }
}
