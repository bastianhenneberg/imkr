import ImkrCore
import SwiftUI

/// `spans` in their looks; a link asks before it opens (`askingLinks`).
func styled(_ spans: [TextSpan]) -> AttributedString {
    spans.reduce(into: AttributedString()) { text, span in
        var piece = AttributedString(span.text)
        var intent = InlinePresentationIntent()
        if span.bold { intent.insert(.stronglyEmphasized) }
        if span.italic { intent.insert(.emphasized) }
        if span.strike { intent.insert(.strikethrough) }
        if span.code {
            intent.insert(.code)
            piece.foregroundColor = Honey.orange.color
        }
        if !intent.isEmpty { piece.inlinePresentationIntent = intent }
        if let link = span.link.flatMap(URL.init(string:)) {
            piece.link = link
            piece.foregroundColor = Honey.blue.color
            piece.underlineStyle = .single
        }
        text += piece
    }
}

func plain(_ spans: [TextSpan]) -> String {
    spans.map(\.text).joined()
}

/// The beginning of `blocks` without its looks, for a row of the list.
func beginning(of blocks: [TextBlock]) -> String {
    let texts = blocks.lazy.map { block in
        switch block {
        case .heading(_, let spans), .paragraph(_, let spans), .quote(let spans): plain(spans)
        case .item(_, let marker, let spans): "\(marker) \(plain(spans))"
        case .code(let text): text
        case .table(_, let rows): rows.flatMap(\.cells).map { plain($0.spans) }.joined(separator: " ")
        case .rule: ""
        }
    }
    // Four blocks fill a row's two lines.
    return texts.filter { !$0.allSatisfy(\.isWhitespace) }.prefix(4).joined(separator: " ")
        .replacing("\n", with: " ")
}
