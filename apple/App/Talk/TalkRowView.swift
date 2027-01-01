import ImkrCore
import SwiftUI

/// One `row` of a conversation; `onOpen` shows all of a row or step that has
/// more, nil where all of it is shown already. One that `goesOn` is the next
/// part of the row above it (Android: talk/TalkRows.kt).
struct TalkRowView: View {
    let row: TalkRow
    @Binding var unfolded: Bool
    var goesOn = false
    let onOpen: ((UInt64) -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            switch row.what {
            case .prompt(let by, let address, let text, let images, let queued):
                TalkPrompt(
                    by: by, address: address, text: text, images: images, queued: queued, at: row.at, goesOn: goesOn)
            case .said(let blocks, _):
                TextBlocksView(blocks: blocks)
                    .foregroundStyle(Honey.text.color)
                    .textSelection(.enabled)
            case .thought(let text):
                TalkThought(text: text, whole: onOpen == nil, goesOn: goesOn, unfolded: $unfolded)
            case .steps(let steps, let files, let added, let removed, let failed):
                TalkSteps(
                    steps: steps, files: files, added: added, removed: removed, failed: failed,
                    unfolded: $unfolded, onOpen: { onOpen?($0) })
            case .note(let kind, let text):
                TalkNoteView(kind: kind, text: text, goesOn: goesOn)
            }
            if row.cut, let onOpen {
                Button("Show all of it") { onOpen(row.order) }
                    .frame(minHeight: 44)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
