import Foundation
import ImkrCore
import Observation

/// Where dictation stands (Android: DictationPhase in pane/Dictation.kt).
enum DictationPhase: Equatable {
    case idle
    /// The microphone records: held, or locked.
    case recording
    /// Let go: the recording is on its way, its text not back yet.
    case turning
}

/// What happened to the microphone, for `Dictation` to act on.
enum DictateStep: Equatable {
    /// Pressed, the permission given: record.
    case start
    /// Slid up while held, or tapped: it records on without the finger, until stop or cancel.
    case lock
    /// Let go, or stopped when locked: the recording goes to the machine.
    case stop
    /// The press was taken away, or the screen left: nothing is sent.
    case cancel
    /// The permission was refused. iOS asks only once: after that only its Settings give it.
    case refused
}

/// What the phone says about a press, beside the machine's problems.
enum DictationNote: Equatable {
    /// Stopped before a word could be said.
    case tooShort
    /// The permission was refused: only iOS's Settings give it now.
    case refused
    /// Recording stopped at the core's limit; what was said so far went.
    case limitReached
    /// The service heard no words.
    case nothingHeard
}

/// What the microphone in the input shows.
struct DictationState: Equatable {
    /// The machine has a speech-to-text service: the microphone shows.
    var offered = false
    var phase = DictationPhase.idle
    /// The latest dictation failed at the machine or in the core, in words.
    var problem: String?
    /// Something about the latest press to say, from the phone.
    var note: DictationNote?
    /// The longest recording, as the core limits it.
    var limitSeconds = 0
    /// Seconds recorded so far, while recording.
    var seconds = 0
    /// Recording without the finger on it: it ends with stop or cancel, not on letting go.
    var locked = false
}

/// A flag set on the main actor and read by the microphone's own task.
private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var get: Bool { lock.withLock { value } }
    func set(_ new: Bool) { lock.withLock { value = new } }
}

/// Dictation into the pane's draft: asks the machine once whether it turns
/// speech into text, records from the `microphone` while the button is held
/// or locked, sends the recording to the machine (`imkr remote`, which hands
/// it to its own speech-to-text service) and puts the text that comes back
/// into the draft at the cursor, to check before sending. It never sends
/// anything to the pane itself (Android: pane/Dictation.kt).
@MainActor
@Observable
final class Dictation {
    private(set) var state: DictationState

    @ObservationIgnored private let client: any ImkrClientProtocol
    @ObservationIgnored private let microphone: any Microphone
    @ObservationIgnored private let limitBytes: Int
    /// Where the text that comes back goes.
    @ObservationIgnored var insert: @MainActor (String) -> Void
    /// The button is still held, or locked: the microphone records.
    @ObservationIgnored private let holding = Flag()
    /// The recording under way is to be thrown away, not sent.
    @ObservationIgnored private let dropped = Flag()
    @ObservationIgnored private var counting: Task<Void, Never>?

    /// Less than a third of a second: let go before a word.
    static let shortest = Recording.bytesPerSecond / 3

    init(
        client: any ImkrClientProtocol, microphone: any Microphone, limitBytes: Int,
        insert: @escaping @MainActor (String) -> Void = { _ in }
    ) {
        self.client = client
        self.microphone = microphone
        self.limitBytes = limitBytes
        self.insert = insert
        state = DictationState(limitSeconds: limitBytes / Recording.bytesPerSecond)
    }

    /// Asks the machine whether it turns speech into text: the microphone shows if so.
    func ask() async {
        let offered = try? await Blocking.run { [client] in try client.dictation() }
        if offered == true { state.offered = true }
    }

    /// Acts on what happened to the microphone.
    func take(_ step: DictateStep) {
        switch step {
        case .start: start()
        case .lock: lock()
        case .stop: stop()
        case .cancel: cancel()
        case .refused: refused()
        }
    }

    /// The button went down: record until stop, cancel or the limit.
    func start() {
        guard state.offered, state.phase == .idle else { return }
        holding.set(true)
        dropped.set(false)
        state.phase = .recording
        state.problem = nil
        state.note = nil
        state.seconds = 0
        state.locked = false
        counting = Task { [weak self] in
            while true {
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self else { return }
                self.state.seconds += 1
            }
        }
        Task { await record() }
    }

    private func record() async {
        let heard: Data?
        do {
            heard = try await microphone.record(limitBytes: limitBytes) { [holding] in holding.get }
        } catch {
            state.phase = .idle
            state.problem = (error as? MicrophoneError)?.message ?? problemText(error)
            heard = nil
        }
        counting?.cancel()
        counting = nil
        holding.set(false)
        state.locked = false
        guard let heard else { return }
        if dropped.get {
            state.phase = .idle
        } else if heard.count < Self.shortest {
            state.phase = .idle
            state.note = .tooShort
        } else {
            await turn(heard)
        }
    }

    /// Records on without the finger: letting go no longer stops it.
    func lock() {
        if state.phase == .recording && holding.get { state.locked = true }
    }

    /// Let go, or stopped when locked: what was recorded goes to the machine.
    func stop() {
        holding.set(false)
    }

    /// Cancelled, or the screen went away mid-recording: nothing is sent, no microphone kept.
    func cancel() {
        dropped.set(true)
        holding.set(false)
    }

    /// The permission was refused.
    func refused() {
        state.note = .refused
    }

    private func turn(_ heard: Data) async {
        state.phase = .turning
        let limited = heard.count >= limitBytes
        do {
            let text = try await Blocking.run { [client] in
                try client.dictate(pcm: heard, sampleRate: UInt32(Recording.sampleRate))
            }
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                state.note = .nothingHeard
            } else {
                insert(text)
                state.note = limited ? .limitReached : nil
            }
        } catch {
            // Nothing goes into the draft: no half text.
            state.problem = problemText(error)
        }
        state.phase = .idle
    }
}

/// `text` put into `draft` in place of `selection` (its end if none), a
/// space apart from words before and after it: the new draft, and where the
/// cursor goes, after the text put in.
func inserting(
    _ text: String, into draft: String, at selection: Range<String.Index>? = nil
) -> (draft: String, cursor: String.Index) {
    let range = selection ?? draft.endIndex..<draft.endIndex
    let before = draft[..<range.lowerBound]
    let after = draft[range.upperBound...]
    let lead = before.isEmpty || before.last?.isWhitespace == true ? "" : " "
    let tail = after.isEmpty || after.first?.isWhitespace == true ? "" : " "
    let put = text.trimmingCharacters(in: .whitespacesAndNewlines)
    let result = String(before) + lead + put + tail + String(after)
    let cursor = result.index(result.startIndex, offsetBy: before.count + lead.count + put.count)
    return (result, cursor)
}
