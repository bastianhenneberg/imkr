import ImkrCore
import SwiftUI

/// An agent's text on the phone: its headings, lists, code, quotes and
/// tables, wrapped to the width. Code keeps its columns and scrolls sideways,
/// or is `wrapped` too where nothing may stay out of sight (Android:
/// answers/TextBlocks.kt).
struct TextBlocksView: View {
    let blocks: [TextBlock]
    var wrapped = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(blocks.indices, id: \.self) { at in
                TextBlockView(block: blocks[at], wrapped: wrapped)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .askingLinks()
    }
}

private struct TextBlockView: View {
    let block: TextBlock
    let wrapped: Bool
    /// How far a list's text stands in, growing with the text.
    @ScaledMetric private var indent = 24.0

    var body: some View {
        switch block {
        case .heading(let level, let spans):
            Text(styled(spans))
                .font(level <= 2 ? .title2.bold() : .headline)
                .padding(.top, 8)
                .accessibilityAddTraits(.isHeader)
        case .paragraph(let depth, let spans):
            Text(styled(spans)).padding(.leading, indent * Double(depth))
        case .item(let depth, let marker, let spans):
            HStack(alignment: .firstTextBaseline, spacing: 0) {
                Text(marker)
                    .foregroundStyle(Honey.accent.color)
                    .frame(minWidth: indent, alignment: .leading)
                Text(styled(spans))
            }
            .padding(.leading, indent * max(0, Double(depth) - 1))
            .accessibilityElement(children: .combine)
        case .quote(let spans):
            Text(styled(spans))
                .foregroundStyle(Honey.muted.color)
                .padding(.leading, 15)
                .overlay(alignment: .leading) {
                    Rectangle().fill(Honey.subtle.color).frame(width: 3)
                }
        case .code(let text):
            Group {
                if wrapped {
                    Text(text)
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    ScrollView(.horizontal) {
                        Text(text).fixedSize().padding(12)
                    }
                }
            }
            .font(.callout.monospaced())
            .background(Honey.surface.color, in: .rect(cornerRadius: 8))
        case .table(let head, let rows):
            VStack(spacing: 8) {
                ForEach(rows.indices, id: \.self) { at in
                    TableCard(names: head.map { plain($0.spans) }, cells: rows[at].cells)
                }
            }
        case .rule:
            Divider()
        }
    }
}

/// A table's row as a card: its first cell as the title, the others under it
/// with their column's name. Columns side by side are too narrow to read on
/// a phone.
private struct TableCard: View {
    let names: [String]
    let cells: [TextCell]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(cells.indices, id: \.self) { at in
                if !cells[at].spans.isEmpty {
                    if at == 0 {
                        Text(styled(cells[at].spans)).bold()
                    } else {
                        Text(named(at))
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Honey.surface.color, in: .rect(cornerRadius: 8))
        .accessibilityElement(children: .combine)
    }

    /// The cell `at` after its column's name.
    private func named(_ at: Int) -> AttributedString {
        guard names.indices.contains(at), !names[at].isEmpty else { return styled(cells[at].spans) }
        var name = AttributedString(names[at] + ": ")
        name.foregroundColor = Honey.muted.color
        return name + styled(cells[at].spans)
    }
}
