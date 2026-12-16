import ImkrCore
import SwiftUI

/// The keys a phone's keyboard lacks and the line typed into the pane, under
/// it, as the Android app draws them (pane/KeyBar.kt, Input.kt): small
/// outlined keys in a row that scrolls sideways, fading out at the right while
/// more keys lie beyond, and a rounded field with its send button.
struct InputBar: View {
    @Binding var draft: String
    let sending: Bool
    let onKey: (PaneKey) -> Void
    let onSend: () -> Void

    var body: some View {
        VStack(spacing: 8) {
            KeyBar(enabled: !sending, onKey: onKey)
            InputLine(draft: $draft, sending: sending, onSend: onSend)
        }
    }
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

/// The line typed into the pane: a rounded field on the surface's colour, the send button at its end.
struct InputLine: View {
    @Binding var draft: String
    let sending: Bool
    let onSend: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            // One line: XCUITest and the existing UI test find it as a text field.
            TextField("", text: $draft, prompt: Text("Text for the pane").foregroundStyle(Honey.muted.color))
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.send)
                .onSubmit(onSend)
                .foregroundStyle(Honey.text.color)
                .padding(.leading, 18)
                .padding(.vertical, 12)
                .accessibilityIdentifier("pane.input")
            Button(action: onSend) {
                Image(systemName: "paperplane.fill")
                    .font(.system(size: 17))
                    .frame(width: 44, height: 44)
                    .background(Circle().fill(Honey.subtle.color))
            }
            .buttonStyle(.plain)
            .foregroundStyle(draft.isEmpty || sending ? Honey.muted.color : Honey.accent.color)
            .disabled(draft.isEmpty || sending)
            .accessibilityLabel("Send")
            .accessibilityIdentifier("pane.send")
            .padding(.trailing, 4)
        }
        .background(RoundedRectangle(cornerRadius: 26).fill(Honey.surface.color))
        .overlay(RoundedRectangle(cornerRadius: 26).strokeBorder(Honey.muted.color, lineWidth: 1))
    }
}
