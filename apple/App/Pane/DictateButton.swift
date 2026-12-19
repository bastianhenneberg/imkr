import SwiftUI

/// The microphone, a circle as small as the send arrow, used as voice
/// messages in chat apps: held, it records and letting go sends the
/// recording to the machine, its text into the field; slid up while held, or
/// just tapped, it locks and records on without the finger; slid left while
/// held, the recording is thrown away. While held, a pill over it shows the
/// way to lock (`LockHint`). Locked, it turns into a stop button
/// with a cancel button beside it. The first press asks for the microphone;
/// until then nothing records. VoiceOver starts a locked recording with one
/// activation and stops it with the next (Android: pane/Dictate.kt).
struct DictateButton: View {
    let dictation: DictationState
    /// The microphone may be used.
    let allowed: () -> Bool
    /// Asks for the microphone; a no is said as `.refused`.
    let onAsk: () -> Void
    let onStep: (DictateStep) -> Void

    /// Slid up this far while held, the recording locks (mobile/look/look.txt, size dictate-lock).
    static let lockSlide = 56.0
    /// Slid left this far while held, the recording is thrown away (look.txt, size dictate-cancel).
    static let cancelSlide = 80.0
    /// The lock hint over a held microphone: as wide as it, this high, this far above it
    /// (look.txt, size lock-hint-*).
    static let lockHintWidth = 36.0
    static let lockHintHeight = 88.0
    static let lockHintGap = 8.0
    /// From the input's end to where the lock hint starts, and the hint's gap
    /// again: the input's padding, the send arrow, the gap before it and the
    /// microphone (InputBar). The dictation line ends there while held.
    static let lockHintClearance = 4 + 36 + 4 + lockHintWidth + lockHintGap
    /// Lifted sooner than this, a press was a tap and locks. Longer than the
    /// shortest recording dictation sends, so a held one is never too short.
    static let tapSeconds = 0.4

    /// What the press under way is.
    private enum Press {
        /// Followed through the gesture, from when it went down.
        case following(HoldGesture, Date)
        /// Locked before it: letting go stops.
        case stopping
        /// It only asked for the microphone.
        case asking
    }

    @State private var press: Press?
    /// How far the finger slid up towards locking, 0 to 1: the lock hint follows it.
    @State private var lift = 0.0
    @GestureState private var touching = false

    var body: some View {
        let recording = dictation.phase == .recording
        let locked = recording && dictation.locked
        HStack(spacing: 4) {
            if locked {
                Button {
                    onStep(.cancel)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 17))
                        .frame(width: 36, height: 36)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(Honey.muted.color)
                .accessibilityLabel("Cancel dictating")
                .accessibilityIdentifier("pane.dictateCancel")
            }
            symbol(locked: locked)
                .frame(width: 36, height: 36)
                .background(Circle().fill(recording ? Honey.danger.color : .clear))
                .contentShape(Circle())
                .overlay(alignment: .top) {
                    if dictation.showsLockHint {
                        LockHint(lift: lift).offset(y: -(Self.lockHintHeight + Self.lockHintGap))
                    }
                }
                .gesture(hold(locked: locked))
                .onChange(of: touching) { _, now in
                    // Lifted without an end: the system, another gesture or the screen took
                    // the press; what was said is kept (HoldGesture.takenAway).
                    if !now, case .following(var gesture, _) = press, let step = gesture.takenAway() {
                        onStep(step)
                    }
                    if !now { press = nil }
                }
                .accessibilityElement()
                .accessibilityLabel(locked ? Text("Stop dictating and send") : Text("Dictate: hold, or tap to lock"))
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { activate(recording: recording) }
                .accessibilityIdentifier("pane.dictate")
        }
    }

    /// A spinner while speech turns into text, a stop square when `locked`, else the microphone.
    @ViewBuilder
    private func symbol(locked: Bool) -> some View {
        switch dictation.phase {
        case .turning:
            ProgressView().tint(Honey.muted.color)
        case .recording:
            Image(systemName: locked ? "stop" : "mic.fill")
                .font(.system(size: 17))
                .foregroundStyle(Honey.onAccent.color)
        case .idle:
            Image(systemName: "mic")
                .font(.system(size: 17))
                .foregroundStyle(Honey.muted.color)
        }
    }

    /// Follows one press from its first touch to its end, saying each step it decides.
    private func hold(locked: Bool) -> some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($touching) { _, touching, _ in touching = true }
            .onChanged { value in
                // Turning the last recording into text: nothing to press.
                guard dictation.phase != .turning else { return }
                if press == nil {
                    if locked {
                        press = .stopping
                    } else if !allowed() {
                        press = .asking
                        onAsk()
                    } else {
                        let gesture = HoldGesture(
                            lockAt: Self.lockSlide, cancelAt: Self.cancelSlide, tapSeconds: Self.tapSeconds)
                        onStep(gesture.down())
                        press = .following(gesture, value.time)
                        lift = 0
                    }
                }
                if case .following(var gesture, let since) = press {
                    lift = min(max(-value.translation.height / Self.lockSlide, 0), 1)
                    let step = gesture.move(dx: value.translation.width, dy: value.translation.height)
                    press = .following(gesture, since)
                    if let step { onStep(step) }
                }
            }
            .onEnded { value in
                switch press {
                case .following(var gesture, let since):
                    if let step = gesture.up(held: value.time.timeIntervalSince(since)) { onStep(step) }
                case .stopping:
                    onStep(.stop)
                case .asking, nil:
                    break
                }
                press = nil
            }
    }

    /// VoiceOver's activation, which is a tap: recording, it stops; without
    /// the microphone allowed, it asks for it; else it starts a locked recording.
    private func activate(recording: Bool) {
        if recording {
            onStep(.stop)
        } else if !allowed() {
            onAsk()
        } else {
            onStep(.start)
            onStep(.lock)
        }
    }
}

/// What dictation has to say over the input: listening, turning, or why it did not work.
struct DictationLine: View {
    let dictation: DictationState

    var body: some View {
        if dictation.phase == .recording {
            let time = "\(dictation.seconds / 60):\(String(format: "%02d", dictation.seconds % 60))"
            // The lock: open while held (slide up to close it), shut once locked.
            // Held, the line ends before the lock hint, which says how to lock.
            HStack(spacing: 4) {
                Image(systemName: dictation.locked ? "lock.fill" : "lock.open")
                    .font(.system(size: 13))
                    .accessibilityIdentifier(dictation.locked ? "pane.dictateLocked" : "pane.dictateHeld")
                said(
                    dictation.locked
                        ? String(localized: "Listening \(time), locked: stop to send")
                        : String(localized: "Listening \(time): release to send, left to cancel"),
                    Honey.danger)
            }
            .foregroundStyle(Honey.danger.color)
            .padding(.trailing, Self.trailing(dictation))
        } else if dictation.phase == .turning {
            said(String(localized: "Turning speech into text…"), Honey.muted)
        } else if let problem = dictation.problem {
            said(problem, Honey.danger)
        } else if let note = dictation.note {
            said(noteText(note), note == .limitReached ? Honey.muted : Honey.danger)
        }
    }

    /// Room after the line: while held, clear of the lock hint over the microphone.
    static func trailing(_ dictation: DictationState) -> Double {
        dictation.showsLockHint ? DictateButton.lockHintClearance : 0
    }

    private func said(_ text: String, _ colour: RGB) -> some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(colour.color)
            .accessibilityIdentifier("pane.dictation")
    }

    private func noteText(_ note: DictationNote) -> String {
        switch note {
        case .tooShort:
            String(localized: "Too short to hear a word: speak, then stop.")
        case .refused:
            String(localized: "Dictation needs the microphone: allow it for imkr in the Settings app, under Apps.")
        case .limitReached:
            limitText(minutes: dictation.limitSeconds / 60)
        case .nothingHeard:
            String(localized: "Nothing was heard.")
        }
    }
}

/// What stopping at the limit of `minutes` says.
func limitText(minutes: Int) -> String {
    minutes == 1
        ? String(localized: "Stopped at 1 minute: the text so far is in the field.")
        : String(localized: "Stopped at \(String(minutes)) minutes: the text so far is in the field.")
}

/// Over the microphone while it is held, not locked: a pill with an open lock
/// and an arrow up, the way to lock. As the finger slides up (`lift`, 0 to 1)
/// the arrow climbs to the lock and fades, and the lock takes the accent
/// colour. Locked, let go or thrown away, it is gone. It takes no touch, so
/// the press stays the microphone's (Android: LockHint in pane/Dictate.kt).
struct LockHint: View {
    let lift: Double
    /// How far the arrow climbs to the lock.
    static let climb = 24.0

    var body: some View {
        VStack(spacing: 0) {
            ZStack {
                Image(systemName: "lock.open").foregroundStyle(Honey.muted.color).opacity(1 - lift)
                Image(systemName: "lock.open").foregroundStyle(Honey.accent.color).opacity(lift)
            }
            Spacer(minLength: 0)
            Image(systemName: "chevron.up")
                .foregroundStyle(Honey.muted.color)
                .offset(y: -lift * Self.climb)
                .opacity(1 - lift)
        }
        .font(.system(size: 15))
        .padding(.vertical, 10)
        .frame(width: DictateButton.lockHintWidth, height: DictateButton.lockHintHeight)
        .background(Capsule().fill(Honey.surface.color))
        .overlay(Capsule().strokeBorder(Honey.muted.color, lineWidth: 1))
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}
