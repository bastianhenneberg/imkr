import ImkrCore

/// A pane's text as the terminal shows it, in its looks (`spans`), where the
/// program's cursor is in it, and the line its screen begins at (`screenTop`),
/// the history above; nil when the machine is too old to say. `cells` are its
/// cells that are not one char one column, `links` its links, a tap on one
/// offers to open or copy it (Android: pane/PaneShown.kt).
struct PaneShown: Equatable, Sendable {
    let text: String
    var cursor: PaneCursor?
    var screenTop: Int?
    var spans: [PaneSpan] = []
    var cells: [PaneCells] = []
    var links: [PaneLink] = []

    /// `screen` without its blank end (`withoutBlankEnd`), and the cells and links past it left out.
    init(_ screen: PaneScreen) {
        let text = withoutBlankEnd(screen.text, cursor: screen.cursor)
        let length = UInt32(text.utf16.count)
        self.text = text
        cursor = screen.cursor
        screenTop = screen.screenTop.map(Int.init)
        spans = screen.spans
        cells = screen.cells.filter { $0.end <= length }
        links = screen.links.filter { $0.end <= length }
    }

    /// `text` with blank lines below so that from its screen's top line
    /// (`screenTop`) on it holds `rows` lines, the rows of the phone's screen:
    /// drawn from the last line up, that line is at the top, as in a terminal.
    /// After Ctrl-L the screen is the prompt alone and the old screen history;
    /// unpadded, the old text stood right above the prompt. Unchanged where the
    /// screen already fills them, or the machine did not say where it begins.
    func onScreen(rows: Int) -> String {
        guard let top = screenTop else { return text }
        let lines = text.utf16.count(where: { $0 == UInt16(UInt8(ascii: "\n")) }) + 1
        let missing = top + rows - lines
        return missing <= 0 ? text : text + String(repeating: "\n", count: missing)
    }
}

/// `text` without a screen's empty rows below the last line that says
/// something, but for those down to the `cursor`'s: where typing shows stays.
func withoutBlankEnd(_ text: String, cursor: PaneCursor?) -> String {
    let chars = Array(text.utf16)
    let newline = UInt16(UInt8(ascii: "\n"))
    // The end of the last line that is not blank; none, nothing is left.
    var end = 0
    var lineStart = 0
    for at in 0...chars.count where at == chars.count || chars[at] == newline {
        if chars[lineStart..<at].contains(where: { !isBlank($0) }) { end = at }
        lineStart = at + 1
    }
    if let cursor {
        var cursorLineEnd = min(max(Int(cursor.offset), 0), chars.count)
        while cursorLineEnd < chars.count && chars[cursorLineEnd] != newline { cursorLineEnd += 1 }
        if cursorLineEnd > end { end = cursorLineEnd }
    }
    return String(decoding: chars[0..<end], as: UTF16.self)
}
