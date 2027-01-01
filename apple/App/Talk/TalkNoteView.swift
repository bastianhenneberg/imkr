import ImkrCore
import SwiftUI

/// Something that happened to the conversation itself.
struct TalkNoteView: View {
    let kind: TalkNote
    let text: String
    let goesOn: Bool

    var body: some View {
        Edged(color: kind == .error ? Honey.magenta.color : Honey.subtle.color) {
            if !goesOn {
                Text(word).font(.caption.weight(.medium))
            }
            if !text.isEmpty {
                Text(text).font(.subheadline)
            }
        }
        .foregroundStyle(Honey.muted.color)
    }

    private var word: LocalizedStringKey {
        switch kind {
        case .compacted: "Summed up to go on"
        case .interrupted: "Interrupted"
        case .error: "Error"
        case .command: "Command"
        }
    }
}
