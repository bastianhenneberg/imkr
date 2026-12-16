import SwiftUI

/// Chips in a row that scrolls sideways, one of them chosen, as Android's filter chips.
struct ChipRow: View {
    /// Each chip's text and whether it is chosen.
    let choices: [(String, Bool)]
    var disabled = false
    let onTap: (Int) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(choices.indices, id: \.self) { i in
                    Chip(text: choices[i].0, selected: choices[i].1) { onTap(i) }
                        .disabled(disabled)
                }
            }
        }
    }
}

/// One filter chip: outlined, filled when chosen, with a check mark then.
struct Chip<Leading: View>: View {
    let text: String
    let selected: Bool
    @ViewBuilder var leading: () -> Leading
    let onTap: () -> Void

    init(text: String, selected: Bool, @ViewBuilder leading: @escaping () -> Leading, onTap: @escaping () -> Void) {
        self.text = text
        self.selected = selected
        self.leading = leading
        self.onTap = onTap
    }

    var body: some View {
        Button(action: onTap) {
            HStack(spacing: 6) {
                if selected {
                    Image(systemName: "checkmark").font(.footnote.weight(.semibold))
                }
                leading()
                Text(text).lineLimit(1)
            }
            .font(.subheadline.weight(.medium))
            .foregroundStyle(Honey.text.color)
            .padding(.horizontal, 12)
            .frame(minHeight: 32)
            .background(Capsule().fill(selected ? Honey.subtle.color : .clear))
            .overlay(Capsule().strokeBorder(selected ? .clear : Honey.muted.color, lineWidth: 1))
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

extension Chip where Leading == EmptyView {
    init(text: String, selected: Bool, onTap: @escaping () -> Void) {
        self.init(text: text, selected: selected, leading: { EmptyView() }, onTap: onTap)
    }
}
