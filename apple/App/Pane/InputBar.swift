import ImkrCore
import SwiftUI

/// The keys a phone's keyboard lacks and the line typed into the pane, under
/// it, as the Android app draws them (pane/KeyBar.kt, Input.kt): small
/// outlined keys in a row that scrolls sideways, fading out at the right while
/// more keys lie beyond, and a rounded field with its send button.
struct InputBar: View {
    @Binding var draft: String
    @Binding var cursor: Range<Int>?
    let sending: Bool
    /// Without it the draft can be written, and nothing goes to the pane.
    var typing = true
    var dictation = DictationState()
    let onKey: (PaneKey) -> Void
    let onSend: (Bool) -> Void
    let onDirect: ([Typed]) -> Void
    var microphone = MicrophoneActions()

    var body: some View {
        VStack(spacing: 8) {
            KeyBar(enabled: typing && !sending, onKey: onKey)
            InputLine(
                draft: $draft, cursor: $cursor, sending: sending, typing: typing, dictation: dictation,
                onSend: onSend, onDirect: onDirect, microphone: microphone)
        }
    }
}

/// What the microphone in the input asks for.
struct MicrophoneActions {
    /// The microphone may be used.
    var allowed: () -> Bool = { false }
    /// Asks for the microphone; a no is said as `.refused`.
    var ask: () -> Void = {}
    var step: (DictateStep) -> Void = { _ in }
}

/// The key bar: each key 34 points high, 40 wide at least, a 0.5 point outline.
struct KeyBar: View {
    let enabled: Bool
    let onKey: (PaneKey) -> Void
    @State private var more = false

    var body: some View {
        GeometryReader { outer in
            ScrollView(.horizontal) {
                HStack(spacing: 6) {
                    ForEach(KeyButton.all, id: \.name) { button in
                        Button {
                            onKey(button.key)
                        } label: {
                            Group {
                                if let symbol = button.symbol {
                                    Image(systemName: symbol).font(.system(size: 15, weight: .medium))
                                } else {
                                    Text(button.name).font(.system(size: 13, weight: .medium))
                                }
                            }
                            .padding(.horizontal, 10)
                            .frame(minWidth: 40, minHeight: 34)
                            .overlay(Capsule().strokeBorder(Honey.muted.opacity(0.6).color, lineWidth: 0.5))
                            .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(Honey.muted.color)
                        .disabled(!enabled)
                        .accessibilityLabel(button.spoken)
                    }
                }
                .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .named("keys")).maxX }) { right in
                    more = right > outer.size.width + 1
                }
            }
            .coordinateSpace(.named("keys"))
            .scrollIndicators(.hidden)
            .mask {
                HStack(spacing: 0) {
                    Rectangle()
                    LinearGradient(colors: [.black, more ? .clear : .black], startPoint: .leading, endPoint: .trailing)
                        .frame(width: 24)
                }
            }
        }
        .frame(height: 34)
    }
}

/// What to type, as chat apps take it: one rounded field over the whole width
/// that grows with its text up to four lines and scrolls inside after that, so
/// the pane above keeps its room. The send arrow sits in it, at its bottom
/// right next to the last line: a tap types the text and presses Enter, a long
/// press offers to type it without Enter. The keyboard symbol at its start
/// switches to typing straight into the pane (`DirectField`) and back; each
/// visit starts with the field. When the machine turns speech into text, a
/// microphone sits before the arrow (`DictateButton`) (Android: pane/Input.kt).
struct InputLine: View {
    @Binding var draft: String
    @Binding var cursor: Range<Int>?
    let sending: Bool
    /// Without it the draft can be written, and nothing goes to the pane.
    var typing = true
    var dictation = DictationState()
    let onSend: (Bool) -> Void
    let onDirect: ([Typed]) -> Void
    var microphone = MicrophoneActions()
    @State private var direct = false

    /// The most lines the field shows before it scrolls inside.
    static let lines = 4

    var body: some View {
        HStack(alignment: .bottom, spacing: 4) {
            Button {
                direct.toggle()
            } label: {
                Image(systemName: "keyboard")
                    .font(.system(size: 17))
                    .frame(width: 36, height: 36)
                    .background(Circle().fill(direct ? Honey.accent.opacity(0.25).color : .clear))
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(direct ? Honey.accent.color : Honey.muted.color)
            .accessibilityLabel(direct ? Text("Back to the text field") : Text("Type straight into the pane"))
            .accessibilityAddTraits(direct ? .isSelected : [])
            .accessibilityIdentifier("pane.directSwitch")
            if direct {
                ZStack(alignment: .leading) {
                    Text(typing ? "Keys go straight to the pane" : "Keys do not go to the pane now")
                        .font(.body)
                        .foregroundStyle(Honey.muted.color)
                    DirectField(onTyped: typing ? onDirect : { _ in })
                }
                // One line, as the text field: the keys view has no height of its own and would take all there is.
                .frame(height: 36)
                .padding(.trailing, 12)
            } else {
                Group {
                    if #available(iOS 18.0, *) {
                        CursorField(draft: $draft, cursor: $cursor)
                    } else {
                        TextField("", text: $draft, prompt: Self.prompt, axis: .vertical)
                    }
                }
                .lineLimit(1...Self.lines)
                .font(.body.monospaced())
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .foregroundStyle(Honey.text.color)
                .frame(minHeight: 36)
                .accessibilityIdentifier("pane.input")
                if dictation.offered {
                    DictateButton(
                        dictation: dictation, allowed: microphone.allowed, onAsk: microphone.ask,
                        onStep: microphone.step)
                }
                SendButton(enabled: typing && !draft.isEmpty && !sending, sending: sending, onSend: onSend)
            }
        }
        .padding(4)
        .background(RoundedRectangle(cornerRadius: 22).fill(Honey.surface.color))
        .overlay(RoundedRectangle(cornerRadius: 22).strokeBorder(Honey.muted.color, lineWidth: 1))
    }
}

extension InputLine {
    /// The field's hint, in the plain font as Android's: only what is typed is monospaced.
    static var prompt: Text {
        Text("Text for the pane").font(.body).foregroundStyle(Honey.muted.color)
    }
}

/// The input's field where iOS tells where its cursor is: dictated text goes
/// there, as on Android, not at the end.
@available(iOS 18.0, *)
private struct CursorField: View {
    @Binding var draft: String
    @Binding var cursor: Range<Int>?
    @State private var selection: TextSelection?

    var body: some View {
        TextField("", text: $draft, selection: $selection, prompt: InputLine.prompt, axis: .vertical)
            .onChange(of: selection) { _, now in
                cursor = offsets(now)
            }
            .onChange(of: cursor) { _, now in
                // Moved by the model (dictated text put in): the field's cursor follows.
                guard let now, now != offsets(selection), now.upperBound <= draft.count else { return }
                let start = draft.index(draft.startIndex, offsetBy: now.lowerBound)
                let end = draft.index(draft.startIndex, offsetBy: now.upperBound)
                selection = TextSelection(range: start..<end)
            }
    }

    /// `selection` as offsets of characters into the draft; nil when there is none or it is not one range.
    private func offsets(_ selection: TextSelection?) -> Range<Int>? {
        guard case .selection(let range) = selection?.indices, range.upperBound <= draft.endIndex else { return nil }
        let start = draft.distance(from: draft.startIndex, to: range.lowerBound)
        return start..<(start + draft.distance(from: range.lowerBound, to: range.upperBound))
    }
}

/// The round send arrow: a tap types the draft with Enter; a long press opens
/// a menu to type it as it is, without Enter. It spins while typing and keeps
/// its name for VoiceOver meanwhile.
private struct SendButton: View {
    let enabled: Bool
    let sending: Bool
    let onSend: (Bool) -> Void

    var body: some View {
        Menu {
            Button("Type only, without Enter") { onSend(false) }
        } label: {
            Group {
                if sending {
                    ProgressView().tint(Honey.muted.color)
                } else {
                    Image(systemName: "paperplane.fill").font(.system(size: 16))
                }
            }
            .frame(width: 36, height: 36)
            .background(Circle().fill(enabled ? Honey.accent.color : Honey.subtle.color))
            .foregroundStyle(enabled ? Honey.onAccent.color : Honey.muted.color)
        } primaryAction: {
            onSend(true)
        }
        .disabled(!enabled)
        .accessibilityLabel("Send")
        .accessibilityHint("Touch and hold to type without Enter")
        .accessibilityIdentifier("pane.send")
    }
}
