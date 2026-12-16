/// Text marked in a pane, from `anchor` to `focus`: offsets in the pane's
/// text, each the place between two chars, in UTF-16 units as the core counts
/// them. A handle moves one of them; past the other, the marking runs the
/// other way. `joined` marks one word broken over full lines (`wordAt`): it
/// is copied as one, without the breaks (Android: pane/Marked.kt, the same
/// rules and the same tests).
struct Marked: Equatable, Sendable {
    var anchor: Int
    var focus: Int
    var joined = false

    var start: Int { min(anchor, focus) }
    var end: Int { max(anchor, focus) }

    /// Whether it marks nothing at all.
    var empty: Bool { anchor == focus }

    /// All of `text`.
    static func all(_ text: String) -> Marked {
        Marked(anchor: 0, focus: text.utf16.count)
    }

    /// The word in `text` at `offset`, as a terminal takes one: the run of
    /// chars without a blank, a path or a link whole. A run that ends a full
    /// line goes on in the next one after its indent, as a link a program
    /// broke over lines does (Claude Code breaks a long link itself, at the
    /// pane's width, the lines after it indented). Full is as wide as the
    /// widest line and at least `width` columns, the pane's width at the
    /// phone's size: `columns` counts the columns from one offset to another.
    /// Brackets and quotes around it that do not pair within it, and a full
    /// stop or comma after it, are left out. Between words: the blanks around
    /// `offset` on its line.
    static func wordAt(
        _ text: String, _ offset: Int, width: Int, columns: @escaping (Int, Int) -> Int = { $1 - $0 }
    ) -> Marked {
        let chars = Array(text.utf16)
        let at = min(max(offset, 0), chars.count)
        if at >= chars.count || isBlank(chars[at]) {
            let blank = { (char: UInt16) in char != newline && isBlank(char) }
            var start = at
            while start > 0 && blank(chars[start - 1]) { start -= 1 }
            var end = at
            while end < chars.count && blank(chars[end]) { end += 1 }
            return Marked(anchor: start, focus: end)
        }
        let lines = TextLines(chars: chars, width: width, columns: columns)
        var start = runStart(chars, at)
        var end = runEnd(chars, at)
        while let before = lines.continued(start) {
            start = runStart(chars, before)
        }
        while let next = lines.continuing(end) {
            end = runEnd(chars, next)
        }
        return trimmed(chars, start, end)
    }

    private static func runStart(_ chars: [UInt16], _ at: Int) -> Int {
        var start = at
        while start > 0 && !isBlank(chars[start - 1]) { start -= 1 }
        return start
    }

    private static func runEnd(_ chars: [UInt16], _ at: Int) -> Int {
        var end = at
        while end < chars.count && !isBlank(chars[end]) { end += 1 }
        return end
    }

    /// `start` to `end` in `chars` without what surrounds a word in prose:
    /// quotes, a full stop or comma after it, brackets around it, and a
    /// bracket that does not pair within it.
    private static func trimmed(_ chars: [UInt16], _ start: Int, _ end: Int) -> Marked {
        var from = start
        var to = end
        func count(_ char: UInt16) -> Int { chars[from..<to].count(where: { $0 == char }) }
        while to > from {
            let first = chars[from]
            let last = chars[to - 1]
            let opener = openers[last]
            let closer = closers[first]
            if trailing.contains(last) || quotes.contains(last) {
                to -= 1
            } else if quotes.contains(first) {
                from += 1
            } else if closer == last && to - from > 1 {
                from += 1
                to -= 1
            } else if let opener, count(last) > count(opener) {
                to -= 1
            } else if let closer, count(first) > count(closer) {
                from += 1
            } else {
                break
            }
        }
        let joined = chars[from..<to].contains(newline)
        return Marked(anchor: from, focus: to, joined: joined)
    }

    /// After a word in prose, not of it.
    private static let trailing = Set(".,;:!?".utf16)
    /// Quotes: never of a link or a path.
    private static let quotes = Set("\"'`".utf16)
    /// Brackets by their closer, and by their opener.
    private static let openers: [UInt16: UInt16] = {
        var openers: [UInt16: UInt16] = [:]
        for (close, open) in zip(")]}>".utf16, "([{<".utf16) { openers[close] = open }
        return openers
    }()
    private static let closers = Dictionary(uniqueKeysWithValues: openers.map { ($0.value, $0.key) })
}

/// One end of `Marked`: the handle that moves it. Moved, the marking is lines as they are, joined no more.
enum MarkEnd: CaseIterable, Sendable {
    case anchor
    case focus

    func of(_ marked: Marked) -> Int {
        self == .anchor ? marked.anchor : marked.focus
    }

    func moved(_ marked: Marked, to: Int) -> Marked {
        self == .anchor ? Marked(anchor: to, focus: marked.focus) : Marked(anchor: marked.anchor, focus: to)
    }
}

/// What `marked` holds of `text`, as it is copied: each line without the
/// blanks at its end, the terminal's empty cells; a `Marked.joined` word as
/// one, without its breaks and indents. Offsets past the text (the blank
/// lines below it on screen) are its end.
func copied(_ text: String, _ marked: Marked) -> String {
    let chars = Array(text.utf16)
    let start = min(max(marked.start, 0), chars.count)
    let end = min(max(marked.end, start), chars.count)
    let lines = chars[start..<end].split(separator: newline, omittingEmptySubsequences: false)
    let kept = lines.map { line -> String in
        var from = line.startIndex
        var to = line.endIndex
        while to > from && isBlank(line[to - 1]) { to -= 1 }
        if marked.joined {
            while from < to && isBlank(line[from]) { from += 1 }
        }
        return String(decoding: line[from..<to], as: UTF16.self)
    }
    return kept.joined(separator: marked.joined ? "" : "\n")
}

/// The lines of `chars`, to follow a word over the breaks of full ones, at
/// least `width` columns: `columns` counts the columns from one offset to
/// another.
private struct TextLines {
    let chars: [UInt16]
    let width: Int
    let columns: (Int, Int) -> Int

    /// The columns of the widest line, its blanks at the end not counted, and at least `width`: a full line's.
    var full: Int {
        var widest = width
        var start = 0
        while start <= chars.count {
            let end = lineEnd(start)
            widest = max(widest, columns(start, trimmedEnd(start, end)))
            start = end + 1
        }
        return widest
    }

    private func trimmedEnd(_ start: Int, _ end: Int) -> Int {
        var to = end
        while to > start && isBlank(chars[to - 1]) { to -= 1 }
        return to
    }

    private func lineStart(_ at: Int) -> Int {
        var start = min(at, chars.count)
        while start > 0 && chars[start - 1] != newline { start -= 1 }
        return start
    }

    private func lineEnd(_ at: Int) -> Int {
        var end = at
        while end < chars.count && chars[end] != newline { end += 1 }
        return end
    }

    /// A run ending at `end` that ends a full line: the offset the next line goes on at after its indent, if it does.
    func continuing(_ end: Int) -> Int? {
        let lineEnd = lineEnd(end)
        let endsFullLine =
            lineEnd < chars.count && trimmedEnd(end, lineEnd) == end && columns(lineStart(end), end) >= full
        guard endsFullLine else { return nil }
        var next = lineEnd + 1
        while next < chars.count && chars[next] != newline && isBlank(chars[next]) { next += 1 }
        return next < chars.count && !isBlank(chars[next]) ? next : nil
    }

    /// A run starting at `start` after its line's indent, where the line before is
    /// full and ends in a char: that char's offset.
    func continued(_ start: Int) -> Int? {
        let lineStart = lineStart(start)
        if lineStart == 0 || chars[lineStart..<start].contains(where: { !isBlank($0) }) { return nil }
        let end = trimmedEnd(self.lineStart(lineStart - 1), lineStart - 1)
        return end > 0 && continuing(end) == start ? end - 1 : nil
    }
}

private let newline = UInt16(UInt8(ascii: "\n"))

/// A blank as Kotlin's `Char.isWhitespace` takes one: line breaks and tabs too.
func isBlank(_ char: UInt16) -> Bool {
    Unicode.Scalar(char)?.properties.isWhitespace ?? false
}
