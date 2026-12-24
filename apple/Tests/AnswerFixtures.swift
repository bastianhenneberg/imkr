import ImkrCore

// The Android app's fake answers (app/src/test/.../answers/Answered.kt), the same values.

func span(_ text: String, bold: Bool = false, code: Bool = false, link: String? = nil) -> TextSpan {
    TextSpan(text: text, bold: bold, italic: false, strike: false, code: code, link: link)
}

private func cells(_ texts: String...) -> [TextCell] {
    texts.map { TextCell(spans: [span($0)]) }
}

/// An answer with everything an agent writes: a heading, a list, code, a table, a link.
let releaseAnswer = KeeperAnswer(
    id: 12, question: "How far is the release, and what is\nstill missing?", text: "## Release …",
    blocks: [
        .heading(level: 2, spans: [span("Release 0.22")]),
        .paragraph(
            depth: 0,
            spans: [
                span("Two of three bees are done. "), span("The iPhone app", bold: true), span(" waits for "),
                span("apple/build.sh", code: true), span(", see "),
                span("the run", link: "https://example.org/run"), span("."),
            ]),
        .item(
            depth: 1, marker: "•", spans: [span("Server and command line are merged and tested on both machines")]),
        .item(depth: 2, marker: "◦", spans: [span("The docs too")]),
        .item(depth: 1, marker: "☐", spans: [span("Your go for the release")]),
        .quote(spans: [span("Release it once the iPhone is through.")]),
        .code(text: "cargo test --workspace --locked   # 983 passed; 0 failed; finished in 41 s"),
        .table(
            head: cells("Part", "State", "Missing"),
            rows: [
                TextRow(cells: cells("Android", "done", "nothing")),
                TextRow(cells: cells("iPhone", "building", "tests on the Mac")),
            ]),
    ], at: 1_765_432_300)

/// A short answer without a question of its own.
let shortAnswer = KeeperAnswer(
    id: 11, question: nil, text: "Leaflet.", blocks: [.paragraph(depth: 0, spans: [span("Leaflet.")])],
    at: 1_765_432_100)
