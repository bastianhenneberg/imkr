import ImkrCore
import SwiftUI

/// A row or step with all that is known of it, over the conversation
/// (Android: talk/TalkSheet.kt).
struct TalkSheet: View {
    let opened: Opened

    var body: some View {
        ScrollView {
            // Line by line: a result can have thousands.
            LazyVStack(alignment: .leading, spacing: 0) {
                if let problem = opened.problem {
                    Text(problem).foregroundStyle(Honey.danger.color)
                } else if let whole = opened.whole {
                    switch whole {
                    case .row(let parts):
                        // In one it can be taller than is good to draw.
                        ForEach(parts.indices, id: \.self) { at in
                            TalkRowView(row: parts[at], unfolded: .constant(true), goesOn: at > 0, onOpen: nil)
                                .padding(.bottom, gap(parts[at]))
                        }
                    case .step(let step, let input, let result, let files, let cut):
                        StepTitle(step: step)
                        if let took = took(step) {
                            Text(took).font(.caption.weight(.medium)).foregroundStyle(Honey.muted.color)
                        }
                        Printed(title: String(localized: "Given"), text: input)
                        ForEach(files.indices, id: \.self) { at in
                            ChangedFile(file: files[at])
                        }
                        Printed(title: String(localized: "Result"), text: result)
                        if cut {
                            Text("Even this is not everything: it was too long. The terminal has the rest.")
                                .foregroundStyle(Honey.muted.color)
                                .padding(.top, 12)
                        }
                    }
                } else {
                    ProgressView()
                        .tint(Honey.accent.color)
                        .frame(maxWidth: .infinity, minHeight: 120)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 24)
            .padding(.bottom, 16)
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Honey.surface.color)
        .accessibilityIdentifier("talk.whole")
    }

    /// Below a part of a row: the edge of a prompt or note is one line.
    private func gap(_ part: TalkRow) -> CGFloat {
        if case .said = part.what { 12 } else { 0 }
    }
}

/// `text` as a program has it, under its `title`; nothing when there is none.
private struct Printed: View {
    let title: String
    let text: String

    var body: some View {
        let parts = printedParts(text)
        if !parts.isEmpty {
            SheetHeading(text: title)
            ForEach(parts.indices, id: \.self) { at in
                PrintedLine(text: parts[at])
            }
        }
    }
}

/// What was changed in a file, line by line.
private struct ChangedFile: View {
    let file: TalkFile

    var body: some View {
        SheetHeading(text: "\(file.path)  \(linesChanged(Int(file.added), Int(file.removed)))")
        ForEach(file.lines.indices, id: \.self) { at in
            // Its sign as well as its colour says which.
            let line = file.lines[at]
            switch line.kind {
            case .added: PrintedLine(text: "+ \(line.text)", color: Honey.success, tint: Honey.success.opacity(0.12))
            case .removed:
                PrintedLine(text: "\u{2212} \(line.text)", color: Honey.danger, tint: Honey.danger.opacity(0.12))
            case .same: PrintedLine(text: "  \(line.text)")
            case .place: PrintedLine(text: line.text, color: Honey.muted)
            }
        }
    }
}

private struct SheetHeading: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.subheadline.bold())
            .foregroundStyle(Honey.text.color)
            .padding(.top, 16)
            .padding(.bottom, 4)
            .accessibilityAddTraits(.isHeader)
    }
}

private struct PrintedLine: View {
    let text: String
    var color = Honey.text
    var tint: RGB?

    var body: some View {
        Text(leftToRight(text))
            .font(.footnote.monospaced())
            .foregroundStyle(color.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(tint?.color ?? .clear)
    }
}

/// The lines of `text` without its blank end, an endless one in parts that
/// can be laid out one at a time; none when it says nothing.
func printedParts(_ text: String, part: Int = 1000) -> [String] {
    guard let end = text.lastIndex(where: { !$0.isWhitespace }) else { return [] }
    return text[...end].split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).flatMap { line in
        var parts: [String] = []
        var rest = line
        while let cut = rest.index(rest.startIndex, offsetBy: part, limitedBy: rest.endIndex), cut < rest.endIndex {
            parts.append(String(rest[..<cut]))
            rest = rest[cut...]
        }
        return parts + [String(rest)]
    }
}
